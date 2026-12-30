//! Searching names as a person types, the same way in every list.

/// What is searched for: words, in any order and with any capitals.
///
/// ```
/// use quasar_ui::search::Search;
///
/// let search = Search::new("oak door");
/// assert!(search.matches("Door (oak)"));
/// assert!(search.rank("Oak door, large") < search.rank("Large oak door"));
/// assert_eq!(search.rank("Oak table"), None);
/// ```
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Search {
    text: String,
    words: Vec<String>,
}

impl Search {
    pub fn new(typed: &str) -> Self {
        let text = typed.trim().to_lowercase();
        let words = text.split_whitespace().map(str::to_owned).collect();
        Self { text, words }
    }

    /// Nothing is searched for: everything matches.
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// How well `text` fits, less being better: 0 if it starts with what was
    /// typed, 1 if it has every word somewhere, and `None` if it doesn't.
    pub fn rank(&self, text: &str) -> Option<u8> {
        if text.is_ascii() {
            return self.rank_with(text, |text, word| {
                let word = word.as_bytes();
                (text.as_bytes().windows(word.len())).any(|part| part.eq_ignore_ascii_case(word))
            });
        }
        self.rank_with(&text.to_lowercase(), |text, word| text.contains(word))
    }

    /// The best rank among several texts of one thing, such as a name and a
    /// description: every text after the first counts for less.
    pub fn best<'a>(&self, texts: impl IntoIterator<Item = &'a str>) -> Option<u32> {
        let texts = texts.into_iter().enumerate();
        let ranks = texts.filter_map(|(i, text)| Some(i as u32 * 2 + u32::from(self.rank(text)?)));
        ranks.min()
    }

    pub fn matches(&self, text: &str) -> bool {
        self.rank(text).is_some()
    }

    fn rank_with(&self, text: &str, has: impl Fn(&str, &str) -> bool) -> Option<u8> {
        let start = text.as_bytes().get(..self.text.len());
        if start.is_some_and(|start| start.eq_ignore_ascii_case(self.text.as_bytes())) {
            return Some(0);
        }
        self.words.iter().all(|word| has(text, word)).then_some(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_finds_words_in_any_order() {
        let search = Search::new("  Big WHEEL ");
        assert_eq!(search.rank("big wheel"), Some(0));
        assert_eq!(search.rank("Wheel, big"), Some(1));
        assert_eq!(search.rank("Wheel"), None);
        assert_eq!(search.best(["Tyre", "a big wheel"]), Some(3));
        assert!(Search::new("ÄRM").matches("Schwenkärmel"));
        assert!(Search::new(" ").is_empty() && Search::new("").matches(""));
    }
}
