use jiff::civil::Date;

use super::Hours;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Activity {
    pub id: i32,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Project {
    pub id: i32,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Issue {
    pub id: i32,
    pub subject: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeEntry {
    /// `None` until Redmine has created the entry.
    pub id: Option<i32>,
    pub date: Date,
    pub hours: Hours,
    pub activity: Activity,
    pub project: Project,
    pub issue: Issue,
    pub comments: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub id: i32,
    pub first_name: String,
    pub last_name: String,
    pub login: String,
    pub admin: bool,
}

impl User {
    pub fn display_name(&self) -> String {
        let name = [self.first_name.as_str(), self.last_name.as_str()]
            .into_iter()
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if name.trim().is_empty() {
            self.login.clone()
        } else {
            name
        }
    }

    pub fn matches_query(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        self.display_name().to_lowercase().contains(&query)
            || self.login.to_lowercase().contains(&query)
    }
}

/// One or two letters standing for a name in an avatar.
pub fn initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().collect();
    match parts.as_slice() {
        [] => "?".to_owned(),
        [single] => single.chars().take(2).collect::<String>().to_uppercase(),
        [first, .., last] => {
            let first = first.chars().next().into_iter();
            first
                .chain(last.chars().next())
                .collect::<String>()
                .to_uppercase()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(first: &str, last: &str, login: &str) -> User {
        User {
            id: 1,
            first_name: first.into(),
            last_name: last.into(),
            login: login.into(),
            admin: false,
        }
    }

    #[test]
    fn display_name_falls_back_to_the_login() {
        assert_eq!(
            "Ada Lovelace",
            user("Ada", "Lovelace", "ada").display_name()
        );
        assert_eq!("Ada", user("Ada", " ", "ada").display_name());
        assert_eq!("ada", user("", "", "ada").display_name());
    }

    #[test]
    fn initials_take_the_first_and_last_names() {
        assert_eq!("AL", initials("Ada King Lovelace"));
        assert_eq!("AD", initials("ada"));
        assert_eq!("?", initials("  "));
    }
}
