//! Labels that differ only in their number, such as "Figure 1.2" and "Figure
//! 1.3". Models call one of them "Abbildung" and the next one "Bild", so one is
//! translated and the others follow it.

use std::collections::HashMap;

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

/// The number of a label, also if a tab or a caption follows it.
pub fn number(text: &str) -> Option<&str> {
    let label = split(text.trim().split('\t').next()?).or_else(|| caption(text))?;
    Some(label.1)
}

/// The translation of `text` after that of another label with the same words.
/// `None` if the number is not in it exactly once, as in "Erster Weltkrieg".
pub fn follow(text: &str, other: &str, translation: &str) -> Option<String> {
    let (words, number) = split(text)?;
    let (other_words, old) = split(other)?;
    if words != other_words {
        return None;
    }
    let [at] = places(translation, old)[..] else {
        return None;
    };
    let (before, after) = (&translation[..at], &translation[at + old.len()..]);
    Some(format!("{before}{number}{after}"))
}

/// The words that a label or a caption begins with, in the source and in the
/// translation: ("Table", "Tableau") for "Table 1: Costs" and "Tableau 1 : Coûts".
/// `None` if the translation does not begin with words and the same number.
pub fn translated_words<'a>(text: &'a str, translation: &'a str) -> Option<(&'a str, &'a str)> {
    let label = |text| split(text).or_else(|| caption(text));
    let ((words, number), (new_words, new_number)) = (label(text)?, label(translation)?);
    (number == new_number).then_some((words, new_words))
}

/// For each kind of label in `labels`, given as [`translated_words`], the words that
/// most of them have in the translation, or the first ones if several are as common.
pub fn common_words<'a>(labels: &[(&'a str, &'a str)]) -> HashMap<&'a str, &'a str> {
    let count = |label| labels.iter().filter(|other| *other == label).count();
    let mut common: HashMap<&str, (&str, usize)> = HashMap::new();
    for label in labels {
        let (best, most) = common.entry(label.0).or_insert((label.1, 0));
        if count(label) > *most {
            (*best, *most) = (label.1, count(label));
        }
    }
    common.into_iter().map(|(k, (best, _))| (k, best)).collect()
}

/// Where `number` is in `text` and not a part of a longer number or a word.
fn places(text: &str, number: &str) -> Vec<usize> {
    let joined =
        |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || is_inside(c) || c == ',');
    let stands_alone = |at: &usize| {
        let mut after = text[at + number.len()..].chars();
        // A full stop or comma can also belong to the sentence.
        let next = after
            .next()
            .filter(|c| !matches!(c, '.' | ',') || joined(after.next()));
        !joined(text[..*at].chars().next_back()) && !joined(next)
    };
    text.match_indices(number)
        .map(|(at, _)| at)
        .filter(stands_alone)
        .collect()
}

/// The labels of a document that a text can refer to, by word and number. Only
/// numbers such as "1.2", which look like a decimal number, are of interest.
#[derive(Default)]
pub struct References(Vec<(String, String)>);

impl References {
    /// Add the label that `text` is, or that it starts with if it is a caption such
    /// as "Figure 1.2: Exports". A label whose translation has another number, as
    /// "Total 1.5" does, is none to refer to.
    pub fn add(&mut self, text: &str, translation: &str) {
        let is_label = |label: &(&str, &str)| !places(translation, label.1).is_empty();
        let label = split(text).filter(is_label).or_else(|| caption(text));
        let Some((words, number)) = label.filter(|(_, n)| n.matches('.').count() == 1) else {
            return;
        };
        let word = words.split_whitespace().next_back().unwrap_or(words);
        let label = (word.to_lowercase(), number.to_string());
        if !self.0.contains(&label) {
            self.0.push(label);
        }
    }

    /// `translation` with the numbers of the labels that `text` refers to as they
    /// are there: "(Abbildung 0,1)" for "(figure 0.1)" names no figure. `None` if
    /// nothing is to be changed.
    pub fn restore(&self, text: &str, translation: &str) -> Option<String> {
        let mut out = translation.to_string();
        for (word, number) in &self.0 {
            let wrong = number.replace('.', ",");
            let cited = places(text, number);
            // Elsewhere in the text the same digits can be a quantity.
            let is_clear = places(text, &wrong).is_empty()
                && cited.iter().all(|&at| ends_with_label(&text[..at], word));
            let changed = places(&out, &wrong);
            if is_clear && changed.len() + places(&out, number).len() == cited.len() {
                for at in changed.into_iter().rev() {
                    out.replace_range(at..at + wrong.len(), number);
                }
            }
        }
        (out != translation).then_some(out)
    }
}

/// The label at the start of a caption: "Figure 1.2: Exports", "Table 3.1. Exports".
fn caption(text: &str) -> Option<(&str, &str)> {
    let end = text
        .match_indices([':', '.'])
        .map(|(at, _)| at)
        .find(|&at| {
            text[at + 1..].starts_with(char::is_whitespace) && split(&text[..at]).is_some()
        })?;
    split(&text[..end])
}

/// Whether the last word of `text` is `word`, in the plural or shortened as in "fig.".
fn ends_with_label(text: &str, word: &str) -> bool {
    let Some(last) = text.split_whitespace().next_back() else {
        return false;
    };
    if !text.ends_with(char::is_whitespace) {
        return false;
    }
    let last = last
        .trim_start_matches(|c: char| !c.is_alphabetic())
        .to_lowercase();
    let short = last.strip_suffix('.').filter(|s| s.chars().count() > 1);
    last == word
        || last.strip_suffix('s') == Some(word)
        || short.is_some_and(|short| word.starts_with(short))
}

/// Of labels with the same words and their translations, one that more than half of
/// them agree with. The others should follow it: "Abbildung 0,1" next to
/// "Abbildung 1.1" has the wrong number, "Bild 1.2" another word.
pub fn leader<'a>(labels: &[(&'a str, &'a str)]) -> Option<(&'a str, &'a str)> {
    let agrees = |leader: &(&str, &str), (text, translation): &(&str, &str)| {
        follow(text, leader.0, leader.1).as_deref() == Some(*translation)
    };
    let is_common = |leader: &&(&'a str, &'a str)| {
        2 * labels.iter().filter(|label| agrees(leader, label)).count() > labels.len()
    };
    labels.iter().find(is_common).copied()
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
    fn the_majority_leads() {
        let odd = ("Figure 0.1", "Abbildung 0,1");
        let (one, two) = (
            ("Figure 1.1", "Abbildung 1.1"),
            ("Figure 1.2", "Abbildung 1.2"),
        );
        assert_eq!(leader(&[odd, one, two]), Some(one));
        assert_eq!(leader(&[odd, one]), None);
        assert_eq!(leader(&[odd]), None);
        let wars = [
            ("World War 1", "Erster Weltkrieg"),
            ("World War 2", "Zweiter Weltkrieg"),
        ];
        assert_eq!(leader(&wars), None);
        let prices = [("Total 1.5", "Gesamt 1,5"), ("Total 2.5", "Gesamt 2,5")];
        assert_eq!(leader(&prices), None);
    }

    #[test]
    fn captions_get_the_most_common_words() {
        assert_eq!(
            translated_words("Table 1: Costs", "Tableau 1 : Coûts"),
            Some(("Table", "Tableau"))
        );
        assert_eq!(
            translated_words("Table 1", "Tableau 1"),
            Some(("Table", "Tableau"))
        );
        for (text, translation) in [
            (
                "World War 1: A history",
                "Erster Weltkrieg: Eine Geschichte",
            ),
            ("Table 1: Costs", "Tableau 2 : Coûts"),
            ("Table 1 shows costs", "Table 1 montre"),
            ("Costs: Table 1", "Coûts : Table 1"),
        ] {
            assert_eq!(translated_words(text, translation), None, "{text}");
        }
        let (a, b, c) = (("Table", "Tableau"), ("Table", "Table"), ("Box", "Boîte"));
        assert_eq!(common_words(&[a, b, c, b, a])["Table"], "Tableau");
        assert_eq!(common_words(&[a, b, c, b])["Table"], "Table");
        assert_eq!(common_words(&[a, b, c, b])["Box"], "Boîte");
    }

    #[test]
    fn references_keep_the_number_of_their_label() {
        let mut labels = References::default();
        labels.add("Figure 0.1", "Abbildung 0.1");
        labels.add("Table 2.3: Exports by country", "Tabelle 2,3: Exporte");
        labels.add("Total 1.5", "Gesamt 1,5");
        labels.add(
            "Nearly 3.5 million people came.",
            "Fast 3,5 Millionen kamen.",
        );
        let restore = |text, translation| labels.restore(text, translation);
        let expect = |s: &str| Some(s.to_string());
        assert_eq!(
            restore("agency (figure 0.1).", "Handlung (Abbildung 0,1)."),
            expect("Handlung (Abbildung 0.1).")
        );
        assert_eq!(
            restore("Fig. 0.1, Tables 2.3", "Abb. 0,1, Tabelle 2,3"),
            expect("Abb. 0.1, Tabelle 2.3")
        );
        assert_eq!(
            restore("Table 2.3: Exports by country", "Tabelle 2,3: Exporte"),
            expect("Tabelle 2.3: Exporte")
        );
        for (text, translation) in [
            ("agency (figure 0.1)", "Handlung (Abbildung 0.1)"),
            ("a rise of 0.1 percent", "ein Anstieg um 0,1 Prozent"),
            (
                "figure 0.1 shows 0.1 percent",
                "Abbildung 0.1 zeigt 0,1 Prozent",
            ),
            ("figure 0.1 shows less", "Abbildung 0,12 zeigt weniger"),
            ("the figure 0.7", "die Zahl 0,7"),
            ("a total 1.5 higher", "insgesamt 1,5 höher"),
            ("nearly 3.5 million", "fast 3,5 Millionen"),
        ] {
            assert_eq!(restore(text, translation), None, "{text}");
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
