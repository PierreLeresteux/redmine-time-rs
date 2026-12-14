//! Text search shared by the help and the user menu: every word must be found, ignoring case and accents.

use std::ops::Range;

use gpui::{FontWeight, HighlightStyle, SharedString, StyledText};

use super::theme::Theme;

#[derive(Default)]
pub(super) struct Query(Vec<Vec<char>>);

impl Query {
    pub(super) fn parse(text: &str) -> Query {
        Query(
            text.split_whitespace()
                .map(|word| word.chars().map(fold).collect())
                .collect(),
        )
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn word_count(&self) -> usize {
        self.0.len()
    }

    /// Where each word of the query is found in `text`, word by word.
    pub(super) fn occurrences(&self, text: &str) -> Vec<Vec<Range<usize>>> {
        let chars: Vec<(usize, char)> = text.char_indices().map(|(at, c)| (at, fold(c))).collect();
        let end_of = |index: usize| chars.get(index).map_or(text.len(), |(at, _)| *at);
        self.0
            .iter()
            .map(|word| {
                chars
                    .windows(word.len())
                    .enumerate()
                    .filter(|(_, window)| window.iter().map(|(_, c)| c).eq(word.iter()))
                    .map(|(start, _)| chars[start].0..end_of(start + word.len()))
                    .collect()
            })
            .collect()
    }

    /// The parts of `text` to highlight when it holds every word of the query, else `None`.
    pub(super) fn marks(&self, text: &str) -> Option<Vec<Range<usize>>> {
        let occurrences = self.occurrences(text);
        occurrences
            .iter()
            .all(|found| !found.is_empty())
            .then(|| merged(occurrences))
    }
}

// Lower case without accents, so that "conges" finds "Congés"; one char for one, to map matches back onto the text.
fn fold(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'à' | 'á' | 'â' | 'ä' => 'a',
        'ç' => 'c',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'î' | 'ï' | 'í' => 'i',
        'ô' | 'ö' | 'ó' => 'o',
        'ù' | 'û' | 'ü' | 'ú' => 'u',
        'ÿ' => 'y',
        '’' => '\'',
        folded => folded,
    }
}

pub(super) fn merged(occurrences: Vec<Vec<Range<usize>>>) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = occurrences.into_iter().flatten().collect();
    ranges.sort_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

pub(super) fn highlighted(
    text: SharedString,
    marks: Vec<Range<usize>>,
    palette: &Theme,
) -> StyledText {
    let style = HighlightStyle {
        background_color: Some(palette.warning_soft),
        color: Some(palette.on_warning_soft),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    StyledText::new(text).with_highlights(marks.into_iter().map(|range| (range, style)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(query: &str, text: &str) -> Vec<&'static str> {
        let text: &'static str = Box::leak(text.to_owned().into_boxed_str());
        merged(Query::parse(query).occurrences(text))
            .into_iter()
            .map(|range| &text[range])
            .collect()
    }

    #[test]
    fn the_search_ignores_case_and_accents() {
        assert_eq!(vec!["Congés"], found("conges", "Les Congés payés"));
        assert_eq!(vec!["été", "ETE"], found("ete", "un été, un ETE"));
    }

    #[test]
    fn each_word_is_found_on_its_own() {
        assert_eq!(vec!["jour", "RTT"], found("rtt jour", "Un jour de RTT"));
    }

    #[test]
    fn overlapping_words_make_one_mark() {
        assert_eq!(vec!["absence"], found("abs sence", "une absence"));
    }

    #[test]
    fn a_text_is_marked_only_when_it_holds_every_word() {
        let query = Query::parse("cam dém");
        assert_eq!(Some(vec![0..3, 8..12]), query.marks("Camille Démo"));
        assert_eq!(None, query.marks("Camille Martin"));
        assert_eq!(Some(Vec::new()), Query::default().marks("Camille"));
    }
}
