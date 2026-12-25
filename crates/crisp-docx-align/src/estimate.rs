//! Word links without a model, for callers that only need to place things such
//! as footnote marks roughly.

use std::collections::HashMap;

use crate::words::{split_words, Word};

/// The character range of every word of `text`. Links from
/// `align_texts` and [`estimate_links`] count these words.
pub fn word_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    split_words(text).iter().map(|w| w.start..w.end).collect()
}

/// Guess which words of a text and its translation belong together: words that
/// occur equally often on both sides (names, numbers) and sentence ends are
/// linked if their order agrees, and the words between them in proportion.
/// Every target word gets a link.
pub fn estimate_links(src_text: &str, tgt_text: &str) -> Vec<(usize, usize)> {
    let (src, tgt) = (split_words(src_text), split_words(tgt_text));
    if src.is_empty() || tgt.is_empty() {
        return Vec::new();
    }
    let (in_src, in_tgt) = (occurrences(&src), occurrences(&tgt));
    let mut same: Vec<(usize, usize)> = in_src
        .iter()
        .filter_map(|(key, s)| Some((s, in_tgt.get(key)?)))
        .filter(|(s, t)| s.len() == t.len())
        .flat_map(|(s, t)| s.iter().copied().zip(t.iter().copied()))
        .collect();
    same.sort_unstable();

    let mut out = Vec::new();
    let (mut s0, mut t0) = (0, 0);
    for (s, t) in longest_rising(&same) {
        spread(&mut out, s0..s, t0..t);
        out.push((s, t));
        (s0, t0) = (s + 1, t + 1);
    }
    spread(&mut out, s0..src.len(), t0..tgt.len());
    out.sort_unstable();
    out
}

/// Where each word stands; all sentence ends count as the same word, other
/// punctuation is left out.
fn occurrences<'a>(words: &[Word<'a>]) -> HashMap<&'a str, Vec<usize>> {
    let mut out: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, w) in words.iter().enumerate() {
        let key = match w.text {
            "." | "!" | "?" | "…" | "。" | "！" | "？" => ".",
            text if text.chars().any(char::is_alphanumeric) => text,
            _ => continue,
        };
        out.entry(key).or_default().push(i);
    }
    out
}

/// The longest chain of `pairs` (sorted) that rises on both sides.
fn longest_rising(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut length = vec![1; pairs.len()];
    let mut before = vec![None; pairs.len()];
    for i in 0..pairs.len() {
        for j in 0..i {
            if pairs[j].0 < pairs[i].0 && pairs[j].1 < pairs[i].1 && length[j] + 1 > length[i] {
                length[i] = length[j] + 1;
                before[i] = Some(j);
            }
        }
    }
    let mut at = (0..pairs.len()).max_by_key(|&i| length[i]);
    let mut out = Vec::new();
    while let Some(i) = at {
        out.push(pairs[i]);
        at = before[i];
    }
    out.reverse();
    out
}

fn spread(out: &mut Vec<(usize, usize)>, src: std::ops::Range<usize>, tgt: std::ops::Range<usize>) {
    for (k, t) in tgt.clone().enumerate() {
        // A stretch without source words belongs to what is around it.
        if !src.is_empty() {
            out.push((src.start + (2 * k + 1) * src.len() / (2 * tgt.len()), t));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_names_and_sentence_ends_are_anchors() {
        let links = estimate_links(
            "In 1990 Smith left. He was old.",
            "1990 ging Smith! Er war alt.",
        );
        // 1990, Smith and both sentence ends.
        for link in [(1, 0), (2, 2), (4, 3), (8, 7)] {
            assert!(links.contains(&link), "{link:?} in {links:?}");
        }
        // Between the ends word by word.
        assert!(links.contains(&(5, 4)) && links.contains(&(7, 6)));
    }

    #[test]
    fn anchors_in_another_order_do_not_cross() {
        let links = estimate_links("Anna met Bob", "Bob traf Anna");
        for (i, a) in links.iter().enumerate() {
            assert!(
                links[i..].iter().all(|b| a.0 <= b.0 && a.1 <= b.1),
                "{links:?}"
            );
        }
    }

    #[test]
    fn different_lengths_and_blank_texts() {
        assert_eq!(
            estimate_links("a b", "c d e f"),
            [(0, 0), (0, 1), (1, 2), (1, 3)]
        );
        assert_eq!(estimate_links("a b c d", "e f"), [(1, 0), (3, 1)]);
        assert!(estimate_links(" ", "a").is_empty());
        assert_eq!(word_ranges(" ab c"), [1..3, 4..5]);
    }
}
