//! The most similar text of the previous version, for a paragraph that has changed.

use crisp_docx_llm::sentences;
use std::collections::HashMap;

use crate::numbers;

/// Less in common than this is another text.
const ENOUGH: f64 = 0.6;

/// Shorter texts are translated without an example.
const FEWEST_WORDS: usize = 4;

/// Texts and their translations.
#[derive(Default)]
pub struct Examples<'a> {
    list: Vec<Example<'a>>,
}

struct Example<'a> {
    text: &'a str,
    translation: &'a str,
    words: Vec<&'a str>,
    counts: HashMap<&'a str, usize>,
}

impl<'a> Examples<'a> {
    pub fn add(&mut self, text: &'a str, translation: &'a str) {
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.len() >= FEWEST_WORDS {
            self.list.push(Example {
                text,
                translation,
                counts: counts(&words),
                words,
            });
        }
    }

    /// The text that is the most similar to `text`, with its translation.
    pub fn find(&self, text: &str) -> Option<(&'a str, &'a str)> {
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.len() < FEWEST_WORDS {
            return None;
        }
        let own = counts(&words);
        let mut best: Option<(f64, &Example)> = None;
        for example in &self.list {
            let least = best.as_ref().map_or(ENOUGH, |b| b.0);
            let share =
                |common: usize| 2.0 * common as f64 / (words.len() + example.words.len()) as f64;
            // Quick to count, and never less than what the words have in order.
            let in_any_order = own.iter().map(|(word, n)| {
                let other = example.counts.get(word).copied().unwrap_or_default();
                other.min(*n)
            });
            if share(in_any_order.sum()) < least {
                continue;
            }
            let similar = share(in_order(&words, &example.words));
            if similar > least || best.is_none() && similar == least {
                best = Some((similar, example));
            }
        }
        best.map(|(_, example)| (example.text, example.translation))
    }
}

/// Give the sentences of `text` that were in the `earlier` text already their earlier
/// translation, in case the model has changed them. Nothing changes unless each
/// sentence has one of its own in both translations.
pub fn keep_sentences(text: &str, earlier: (&str, &str), translation: &str) -> Option<String> {
    let (old, old_translation) = earlier;
    let (new, now) = (sentences(text), sentences(translation));
    let (old_from, old_to) = (sentences(old), sentences(old_translation));
    if new.len() != now.len() || old_from.len() != old_to.len() {
        return None;
    }
    let mut out = translation.to_string();
    let mut next = old_from.len();
    // From the end, so that the places before stay valid.
    for (from, to) in new.into_iter().zip(now).rev() {
        let sentence = &text[from];
        let Some(i) = (0..next).rfind(|&i| old[old_from[i].clone()] == *sentence) else {
            continue;
        };
        next = i;
        let (kept, answer) = (
            &old_translation[old_to[i].clone()],
            &translation[to.clone()],
        );
        let [a, b] = [kept, answer].map(|s| s.split_whitespace().collect::<Vec<_>>());
        // Another number or hardly a word in common: these are two sentences.
        let is_same = 5 * in_order(&a, &b) >= a.len().max(b.len())
            && numbers::changed(kept, answer) == (Vec::new(), Vec::new());
        if is_same {
            out.replace_range(to, kept);
        }
    }
    (out != translation).then_some(out)
}

fn counts<'a>(words: &[&'a str]) -> HashMap<&'a str, usize> {
    let mut out = HashMap::new();
    for word in words {
        *out.entry(*word).or_default() += 1;
    }
    out
}

/// How many words two texts have in common in the same order.
fn in_order(a: &[&str], b: &[&str]) -> usize {
    let mut row = vec![0; b.len() + 1];
    for word in a {
        let mut above_left = 0;
        for (j, other) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if word == other {
                above_left + 1
            } else {
                above.max(row[j])
            };
            above_left = above;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_similar_text() {
        let mut examples = Examples::default();
        for (text, translation) in [
            ("Rents rose in all large cities.", "1"),
            ("Rents rose in all large cities in 2012.", "2"),
            ("In large cities all rents rose.", "3"),
            ("Rents rose", "4"),
        ] {
            examples.add(text, translation);
        }
        let find = |text| examples.find(text).map(|(_, translation)| translation);
        assert_eq!(find("Rents rose in all large cities in 2015."), Some("2"));
        assert_eq!(find("Rents rose in most large cities."), Some("1"));
        assert_eq!(find("Rents fell"), None);
        assert_eq!(find("Water is a human right in all countries."), None);
    }

    #[test]
    fn unchanged_sentences_keep_their_translation() {
        let old = "Rents rose in 2012. The welfare state is weak here.";
        let checked = "Die Mieten stiegen 2012. Der Sozialstaat ist hier brüchig.";
        let text = "Rents rose in 2015. The welfare state is weak here.";
        let answer = "Die Mieten stiegen 2015. Der Wohlfahrtsstaat ist hier schwach.";
        let keep = |text, answer| keep_sentences(text, (old, checked), answer);
        assert_eq!(
            keep(text, answer).as_deref(),
            Some("Die Mieten stiegen 2015. Der Sozialstaat ist hier brüchig.")
        );
        // One sentence for two, or another sentence in its place.
        assert_eq!(
            keep(text, "Mieten stiegen 2015, der Staat ist hier schwach."),
            None
        );
        assert_eq!(
            keep(text, "Hier ist er schwach. Die Mieten stiegen 2015."),
            None
        );
        assert_eq!(keep(old, checked), None);
    }

    #[test]
    fn words_in_order() {
        assert_eq!(
            in_order(&["a", "b", "c", "d"], &["b", "x", "a", "c", "d"]),
            3
        );
        assert_eq!(in_order(&[], &["a"]), 0);
    }
}
