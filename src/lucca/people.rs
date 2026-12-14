use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use super::client::{LuccaClient, LuccaError, LuccaResult};
use super::model::{LuccaCookie, LuccaPerson};
use crate::domain::User;

/// `in_planning`: the signed-in user has that person, and so their absences, in their own Lucca planning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LuccaMatch {
    pub person: LuccaPerson,
    pub in_planning: bool,
}

/// The Lucca person a Redmine user stands for: same letters in the first and last name, whatever the case, the accents
/// and what separates the letters (hyphens, apostrophes, spaces). Homonyms give no match rather than a guess.
pub fn find_lucca_person<'a>(user: &User, people: &'a [LuccaPerson]) -> Option<&'a LuccaPerson> {
    let first_name = base_letters(&user.first_name);
    let last_name = base_letters(&user.last_name);
    if last_name.is_empty() {
        return None;
    }
    let mut matches = people.iter().filter(|person| {
        base_letters(&person.first_name) == first_name
            && base_letters(&person.last_name) == last_name
    });
    let person = matches.next()?;
    matches.next().is_none().then_some(person)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FindPersonError {
    /// Nobody matched, but Lucca refused a list of people the person may well be in.
    Unreadable(LuccaError),
    /// Lucca could not be read at all, such as an expired session or a network failure.
    Lucca(LuccaError),
}

/// Looks among the whole directory and the signed-in user's planning together, so that homonyms are told apart across
/// the company. Lucca may refuse either list: the other one is enough to find someone, not to say nobody matches.
pub fn find_person(
    client: &LuccaClient,
    cookies: &[LuccaCookie],
    user: &User,
) -> Result<Option<LuccaMatch>, FindPersonError> {
    let (directory, planning) = std::thread::scope(|scope| {
        let directory = scope.spawn(|| client.directory_people(cookies));
        let planning = client.planning_people(cookies);
        (directory.join().expect("directory read panicked"), planning)
    });
    let directory = PeopleRead::of(directory)?;
    let planning = PeopleRead::of(planning)?;
    let mut everyone = directory.people.clone();
    for person in &planning.people {
        if !everyone.iter().any(|known| known.id == person.id) {
            everyone.push(person.clone());
        }
    }
    let Some(person) = find_lucca_person(user, &everyone) else {
        return match directory.refusal.or(planning.refusal) {
            Some(refusal) => Err(FindPersonError::Unreadable(refusal)),
            None => Ok(None),
        };
    };
    let in_planning = planning
        .people
        .iter()
        .any(|colleague| colleague.id == person.id);
    Ok(Some(LuccaMatch {
        person: person.clone(),
        in_planning,
    }))
}

struct PeopleRead {
    people: Vec<LuccaPerson>,
    refusal: Option<LuccaError>,
}

impl PeopleRead {
    /// Only a refusal leaves the other list to decide; an expired session or a network failure ends the search.
    fn of(read: LuccaResult<Vec<LuccaPerson>>) -> Result<PeopleRead, FindPersonError> {
        match read {
            Ok(people) => Ok(PeopleRead {
                people,
                refusal: None,
            }),
            Err(refusal @ LuccaError::Api { .. }) => Ok(PeopleRead {
                people: Vec::new(),
                refusal: Some(refusal),
            }),
            Err(error) => Err(FindPersonError::Lucca(error)),
        }
    }
}

/// ʼ, ʻ and ʽ are modifier letters to Unicode, but apostrophes in names; other modifier letters, such as 々, are letters.
const APOSTROPHE_LETTERS: [char; 3] = ['\u{02BC}', '\u{02BB}', '\u{02BD}'];

/// The name reduced to what the Kotlin app's collator compared at primary strength: its letters and marks, without the
/// generic diacritics, in lower case, with ligatures and letters Unicode does not decompose (ø, ł, đ…) spelled out.
fn base_letters(name: &str) -> String {
    let letters = name
        .chars()
        .filter(|c| (c.is_alphabetic() && !APOSTROPHE_LETTERS.contains(c)) || is_combining_mark(*c))
        .nfd()
        .flat_map(char::to_lowercase)
        .filter(|c| !is_generic_diacritic(*c));
    let mut base = String::with_capacity(name.len());
    for letter in letters {
        match spelled_out(letter) {
            Some(spelling) => base.push_str(spelling),
            None => base.push(letter),
        }
    }
    base
}

/// The combining diacritics shared by all scripts weigh only at secondary strength; a mark of its own script, such as a
/// Devanagari vowel sign, is a letter of the name.
fn is_generic_diacritic(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}')
}

/// Ligatures, and the letters the Kotlin app added to the collator rules since Unicode does not decompose them.
fn spelled_out(c: char) -> Option<&'static str> {
    Some(match c {
        'œ' => "oe",
        'æ' => "ae",
        'ß' => "ss",
        'ø' => "o",
        'ł' => "l",
        'đ' | 'ð' => "d",
        'ı' => "i",
        'ħ' => "h",
        'ŧ' => "t",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::http::fake::{FakeTransport, ok, status};

    fn person(id: i32, first: &str, last: &str) -> LuccaPerson {
        LuccaPerson {
            id,
            first_name: first.to_owned(),
            last_name: last.to_owned(),
        }
    }

    fn user(first: &str, last: &str, login: &str) -> User {
        User {
            id: 10,
            first_name: first.to_owned(),
            last_name: last.to_owned(),
            login: login.to_owned(),
            admin: false,
        }
    }

    #[test]
    fn the_same_name_matches_whatever_the_case_accents_and_hyphens() {
        let helene = person(1, "Hélène", "DUPONT-MARTIN");
        let jean = person(2, "Jean", "DUPONT");
        let people = [jean, helene.clone()];

        assert_eq!(
            Some(&helene),
            find_lucca_person(&user("Helene", "Dupont Martin", "hdupont-martin"), &people)
        );
    }

    #[test]
    fn a_name_written_another_way_is_the_same_name() {
        let spellings = [
            ("Hélène", "HELENE"),
            ("Hélène", "He\u{0301}le\u{0300}ne"),
            ("François", "Francois"),
            ("Noël", "Noel"),
            ("Jean-Pierre", "Jean Pierre"),
            ("Jean-Pierre", "JeanPierre"),
            ("O'Brien", "O\u{2019}Brien"),
            ("N'Diaye", "Ndiaye"),
            ("N'Diaye", "N\u{02BC}Diaye"),
            ("D'Angelo", "D Angelo"),
            ("St. Clair", "St Clair"),
            ("Lebœuf", "LEBOEUF"),
            ("Lætitia", "Laetitia"),
            ("Strauß", "Strauss"),
            ("Søren", "Soren"),
            ("Łukasz", "Lukasz"),
            ("Đorđe", "Dorde"),
            ("Đorđe", "ÐORÐE"),
            ("Işık", "Isik"),
            ("Ħamrun", "Hamrun"),
            ("Ŧomas", "Tomas"),
            ("Pal·larès", "Pallares"),
            ("Nguyễn", "Nguyen"),
        ];

        for (redmine, lucca) in spellings {
            let people = [person(1, lucca, lucca)];
            assert_eq!(
                Some(&people[0]),
                find_lucca_person(&user(redmine, redmine, "login"), &people),
                "{redmine} / {lucca}"
            );
        }
    }

    #[test]
    fn another_letter_makes_another_name() {
        let names = [
            ("Jean", "Jeanne"),
            ("Dupont", "Dupond"),
            ("Marie", "Maria"),
            ("Lea", "Leo"),
            ("Martin", "Martine"),
            ("佐々木", "佐木"),
            ("राम", "रम"),
        ];

        for (redmine, lucca) in names {
            let people = [person(1, lucca, "Durand")];
            assert_eq!(
                None,
                find_lucca_person(&user(redmine, "Durand", "login"), &people),
                "{redmine} / {lucca}"
            );
        }
    }

    #[test]
    fn the_login_never_stands_in_for_a_name_written_with_other_letters() {
        let people = [
            person(2, "Jean", "DUPONT"),
            person(1, "Hélène", "DUPONT-MARTIN"),
        ];

        assert_eq!(
            None,
            find_lucca_person(&user("Juju", "Dupont", "jdupont"), &people)
        );
    }

    #[test]
    fn homonyms_are_never_guessed_between() {
        let people = [person(2, "Jean", "DUPONT"), person(4, "Jean", "Dupont")];

        assert_eq!(
            None,
            find_lucca_person(&user("Jean", "Dupont", "jdupont"), &people)
        );
    }

    #[test]
    fn people_told_apart_by_an_accent_only_are_homonyms() {
        let people = [person(2, "Jean", "DUPONT"), person(4, "Jéan", "Dupont")];

        assert_eq!(
            None,
            find_lucca_person(&user("Jean", "Dupont", "jdupont"), &people)
        );
    }

    #[test]
    fn letters_beyond_the_basic_plane_are_compared_not_dropped() {
        let people = [person(1, "Taro", "\u{20BB7}田")];

        assert_eq!(
            None,
            find_lucca_person(&user("Taro", "田", "login"), &people)
        );
    }

    const JEAN: &str = r#"{"id":1,"firstName":"Jean","lastName":"Dupont"}"#;
    const PAUL: &str = r#"{"id":2,"firstName":"Paul","lastName":"Durand"}"#;

    /// `None` stands for a list Lucca refuses to give.
    fn planning_and_directory(planning: Option<&str>, directory: Option<&str>) -> LuccaClient {
        let (planning, directory) = (planning.map(str::to_owned), directory.map(str::to_owned));
        let transport = FakeTransport::new(move |request| {
            let is_planning = request.path() == "/timmi-absences/api/planning/v1.0/users";
            match (
                is_planning,
                if is_planning { &planning } else { &directory },
            ) {
                (_, None) => status(403, ""),
                (true, Some(people)) => ok(format!(r#"{{"items":[{people}]}}"#)),
                (false, Some(people)) => ok(format!(r#"{{"data":{{"items":[{people}]}}}}"#)),
            }
        });
        LuccaClient::with_transport("https://lucca.test", Arc::new(transport))
    }

    fn cookies() -> Vec<LuccaCookie> {
        vec![LuccaCookie {
            name: "authToken".into(),
            value: "abc".into(),
        }]
    }

    fn found(client: &LuccaClient, user: &User) -> Result<Option<(i32, bool)>, FindPersonError> {
        find_person(client, &cookies(), user)
            .map(|found| found.map(|m| (m.person.id, m.in_planning)))
    }

    #[test]
    fn someone_outside_the_planning_is_found_in_the_directory() {
        let api = planning_and_directory(Some(JEAN), Some(&format!("{JEAN},{PAUL}")));

        assert_eq!(
            Ok(Some((2, false))),
            found(&api, &user("Paul", "Durand", "pdurand"))
        );
    }

    #[test]
    fn someone_of_the_planning_is_told_to_be_in_it() {
        let api = planning_and_directory(Some(JEAN), Some(&format!("{JEAN},{PAUL}")));

        assert_eq!(
            Ok(Some((1, true))),
            found(&api, &user("Jean", "Dupont", "jdupont"))
        );
    }

    #[test]
    fn a_homonym_outside_the_planning_leaves_nobody_picked() {
        let homonym = r#"{"id":9,"firstName":"JEAN","lastName":"DUPONT"}"#;
        let api = planning_and_directory(Some(JEAN), Some(&format!("{JEAN},{homonym}")));

        assert_eq!(Ok(None), found(&api, &user("Jean", "Dupont", "jdupont")));
    }

    #[test]
    fn a_refused_directory_still_lets_a_planning_colleague_be_found() {
        let api = planning_and_directory(Some(JEAN), None);

        assert_eq!(
            Ok(Some((1, true))),
            found(&api, &user("Jean", "Dupont", "jdupont"))
        );
    }

    #[test]
    fn a_refused_planning_still_lets_someone_of_the_directory_be_found() {
        let api = planning_and_directory(None, Some(JEAN));

        assert_eq!(
            Ok(Some((1, false))),
            found(&api, &user("Jean", "Dupont", "jdupont"))
        );
    }

    #[test]
    fn nobody_is_declared_missing_from_a_list_lucca_refused() {
        let api = planning_and_directory(Some(JEAN), None);

        assert!(matches!(
            found(&api, &user("Paul", "Durand", "pdurand")),
            Err(FindPersonError::Unreadable(_))
        ));
    }

    #[test]
    fn a_user_without_a_last_name_matches_nobody() {
        let people = [person(5, "Jean", "")];

        assert_eq!(None, find_lucca_person(&user("Jean", "-", "jean"), &people));
    }
}
