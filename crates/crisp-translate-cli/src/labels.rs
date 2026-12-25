//! Labels that differ only in their number, such as "Figure 1.2" and "Figure
//! 1.3". Models call one of them "Abbildung" and the next one "Bild", so one is
//! translated and the others follow it.

/// The words and the number of a label; what they have in common is the words.
fn split(text: &str) -> Option<(&str, &str)> {
    let (words, number) = text.trim().rsplit_once(char::is_whitespace)?;
    let words = words.trim_end();
    let is_word = |w: &str| w.trim_end_matches('.').chars().all(char::is_alphabetic);
    let is_label = (1..=2).contains(&words.split_whitespace().count())
        && words.split_whitespace().all(is_word)
        && number.starts_with(|c: char| c.is_ascii_digit())
        && number.ends_with(|c: char| c.is_ascii_digit())
        && number.chars().all(|c| c.is_ascii_digit() || is_inside(c));
    is_label.then_some((words, number))
}

/// What can stand between the digits of a label's number.
fn is_inside(c: char) -> bool {
    matches!(c, '.' | '-' | '–')
}

/// The words of a label, by which labels belong together.
pub fn words(text: &str) -> Option<&str> {
    split(text).map(|(words, _)| words)
}

/// The translation of `text` after that of another label with the same words.
/// `None` if the number is not in it exactly once, as in "Erster Weltkrieg".
pub fn follow(text: &str, other: &str, translation: &str) -> Option<String> {
    let (words, number) = split(text)?;
    let (other_words, old) = split(other)?;
    if words != other_words {
        return None;
    }
    let joined = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || is_inside(c));
    let mut places = translation.match_indices(old).filter(|(at, _)| {
        let mut after = translation[at + old.len()..].chars();
        // A full stop can also end the label.
        let next = after.next().filter(|c| *c != '.' || joined(after.next()));
        !joined(translation[..*at].chars().next_back()) && !joined(next)
    });
    let (at, _) = places.next()?;
    let (before, after) = (&translation[..at], &translation[at + old.len()..]);
    places
        .next()
        .is_none()
        .then(|| format!("{before}{number}{after}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_with_the_same_words_belong_together() {
        assert_eq!(words("Figure 1.3"), Some("Figure"));
        assert_eq!(words("Suppl. Fig. 12"), Some("Suppl. Fig."));
        for text in [
            "Figure",
            "1.3",
            "Figure 1.3 shows",
            "Figure 1a",
            "The war of 1914",
            "Figure 1.",
            "(Figure 1",
        ] {
            assert_eq!(words(text), None, "{text}");
        }
    }

    #[test]
    fn a_label_follows_another() {
        let follow = |text, translation| follow(text, "Figure 1.2", translation);
        let expect = |s: &str| Some(s.to_string());
        assert_eq!(
            follow("Figure 2.10", "Abbildung 1.2"),
            expect("Abbildung 2.10")
        );
        assert_eq!(follow("Figure 2", "1.2. ábra"), expect("2. ábra"));
        assert_eq!(follow("Figure 2", "图1.2"), None);
        assert_eq!(follow("Figure 2", "Abbildung 1,2"), None);
        assert_eq!(follow("Figure 2", "Abbildung 11.2"), None);
        assert_eq!(follow("Figure 2", "Abbildung 1.2.3"), None);
        assert_eq!(follow("Figure 2", "1.2 Abbildung 1.2"), None);
        assert_eq!(follow("Table 2", "Abbildung 1.2"), None);
    }
}
