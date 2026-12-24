//! The word split shared by the aligner and the format transfer. Word indices
//! in alignment edges only mean something if both sides split the same way.

use unicode_segmentation::UnicodeSegmentation;

/// One word: character range (end exclusive) and text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Word<'a> {
    pub start: usize,
    pub end: usize,
    pub text: &'a str,
}

/// Split at Unicode word boundaries (UAX #29) and drop whitespace. Punctuation
/// marks are words of their own, as the aligners expect; contractions such as
/// `don't` stay whole. Chinese characters and hiragana are one word each.
pub(crate) fn split_words(s: &str) -> Vec<Word<'_>> {
    let mut out = Vec::new();
    let mut start = 0;
    for text in s.split_word_bounds() {
        let end = start + text.chars().count();
        if !text.chars().all(char::is_whitespace) {
            out.push(Word { start, end, text });
        }
        start = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(s: &str) -> Vec<&str> {
        split_words(s).iter().map(|w| w.text).collect()
    }

    #[test]
    fn punctuation_is_separate_and_contractions_are_not() {
        assert_eq!(
            texts("„Don't“, he said (3.5 km)."),
            ["„", "Don't", "“", ",", "he", "said", "(", "3.5", "km", ")", "."]
        );
    }

    #[test]
    fn unspaced_scripts_are_split() {
        assert_eq!(texts("机器学习。"), ["机", "器", "学", "习", "。"]);
    }

    #[test]
    fn ranges_count_characters_and_marks_stay_attached() {
        // "é" as e + combining acute: two characters, one word.
        let w = split_words("  cafe\u{301}\u{a0}ß!");
        assert_eq!(
            w.iter().map(|w| (w.start, w.end)).collect::<Vec<_>>(),
            [(2, 7), (8, 9), (9, 10)]
        );
    }

    #[test]
    fn blank_text_has_no_words() {
        assert!(split_words(" \t\n\u{a0}").is_empty());
    }
}
