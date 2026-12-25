//! The translation of an earlier version of the document.
//!
//! Paragraphs that have not changed since then keep their translation, also if
//! someone has corrected it. Only the others go to the model, those that have changed
//! a little together with their previous version and its translation.
//!
//! Which paragraph is the translation of which follows from the ids that Word gives
//! to paragraphs, from numbers that occur only once, and between these from the
//! position. Where paragraphs were added or removed, only pairs that are certain by
//! their length, names and punctuation count.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::Hash;
use std::ops::Range;
use std::path::Path;

use anyhow::{Context, Result};
use crisp_docx_core::{matching_parts, Emphasis, Links, Package, Story};
use crisp_docx_llm::is_untranslated;

use crate::gaps::certain_pairs;
use crate::similar::Examples;
use crate::{labels, numbers, pieces};

/// Paragraphs of the same places in two lists.
type Section = (Range<usize>, Range<usize>);

/// Something of the paragraphs of a part, each with that of its translation.
type Pairs<T> = Vec<(T, Option<T>)>;

pub struct Previous {
    /// The texts of each part.
    parts: HashMap<String, Pairs<String>>,
    emphasis: HashMap<String, Pairs<Emphasis>>,
    links: HashMap<String, Pairs<Links>>,
    /// Sorted, so that equal runs give equal results.
    anywhere: BTreeMap<String, String>,
    /// Paragraphs in the source whose translation was not found.
    pub unmatched: usize,
}

impl Previous {
    pub fn open(source: &Path, translation: &Path) -> Result<Self> {
        let open = |path: &Path| {
            crisp_docx_core::open(path).with_context(|| format!("opening {}", path.display()))
        };
        Self::read(&open(source)?, &open(translation)?)
            .context("comparing the previous version with its translation")
    }

    fn read(source: &Package, translation: &Package) -> Result<Self> {
        let mut parts = HashMap::new();
        let mut emphasis = HashMap::new();
        let mut links = HashMap::new();
        let mut unmatched = 0;
        for (of_source, of_translation) in matching_parts(source, translation)? {
            let from = Story::open(source, &of_source)?;
            let to = Story::open(translation, &of_translation)?;
            let (texts, translated) = (from.texts(), to.texts());
            let mut emphasized = without_translation(from.emphasis());
            let mut linked = without_translation(from.links(source)?);
            let (emphasized_to, linked_to) = (to.emphasis(), to.links(translation)?);
            let (from, to) = (from.paragraph_ids(), to.paragraph_ids());
            let mut found: Vec<Option<String>> = vec![None; texts.len()];
            for (i, j) in pairs(&texts, &from, &translated, &to) {
                found[i] = Some(translated[j].clone());
                if let Some((_, to)) = emphasized.get_mut(i) {
                    *to = emphasized_to.get(j).cloned();
                }
                if let Some((_, to)) = linked.get_mut(i) {
                    *to = linked_to.get(j).cloned();
                }
            }
            let has_words = |text: &str| !pieces::pieces(text).is_empty();
            let mut with_words = texts.iter().zip(&found).filter(|(t, _)| has_words(t));
            // For example comments that were left out.
            if with_words.all(|(text, to)| to.as_ref() == Some(text)) {
                continue;
            }
            let texts = texts.into_iter().zip(found).map(|(text, to)| {
                unmatched += usize::from(to.is_none() && has_words(&text));
                let to = to.filter(|to| {
                    // A program that updated the fields can have put an error into it.
                    let is_broken = labels::number(&text).is_some_and(|number| {
                        let new = first_number(to);
                        !new.is_empty() && new != digits(number)
                    });
                    !to.trim().is_empty() && !is_untranslated(&text, to) && !is_broken
                });
                (text, to)
            });
            emphasis.insert(of_source.clone(), emphasized);
            links.insert(of_source.clone(), linked);
            parts.insert(of_source, texts.collect::<Pairs<_>>());
        }

        let mut counts: HashMap<(&str, &str), usize> = HashMap::new();
        let mut best: HashMap<&str, (usize, &str)> = HashMap::new();
        let mut names: Vec<&String> = parts.keys().collect();
        names.sort();
        for (text, to) in names.into_iter().flat_map(|name| &parts[name]) {
            let Some(to) = to else { continue };
            let count = counts.entry((text, to)).or_default();
            *count += 1;
            let known = best.entry(text).or_insert((0, to));
            if *count > known.0 {
                *known = (*count, to);
            }
        }
        let anywhere = best
            .into_iter()
            .map(|(text, (_, to))| (text.to_string(), to.to_string()))
            .collect();
        Ok(Previous {
            parts,
            emphasis,
            links,
            anywhere,
            unmatched,
        })
    }

    /// The previous texts with a translation, for paragraphs that have changed.
    pub fn examples(&self) -> Examples<'_> {
        let mut out = Examples::default();
        let mut seen = HashSet::new();
        for (text, to) in &self.anywhere {
            for (piece, to) in pieces::pairs(text, to) {
                if seen.insert(piece) {
                    out.add(piece, to);
                }
            }
        }
        out
    }

    /// The previous translations of `texts`, the paragraphs of `part` now. Equal
    /// texts can have different ones, so the place counts first.
    pub fn translations(&self, part: &str, texts: &[String]) -> Vec<Option<String>> {
        let mut out: Vec<Option<String>> = vec![None; texts.len()];
        for (i, j) in self.places(part, texts) {
            out[j].clone_from(&self.parts[part][i].1);
        }
        for (to, text) in out.iter_mut().zip(texts) {
            if to.is_none() {
                *to = self.anywhere.get(text).cloned();
            }
        }
        out
    }

    /// What is emphasized in the previous translations of the paragraphs of `story`,
    /// for those where the source has not changed in this respect either.
    pub fn emphasis(&self, story: &Story) -> Vec<Option<Emphasis>> {
        self.unchanged(story, &self.emphasis, &story.emphasis())
    }

    /// The same for their links. `pkg` is the package of `story`.
    pub fn links(&self, story: &Story, pkg: &Package) -> Result<Vec<Option<Links>>> {
        Ok(self.unchanged(story, &self.links, &story.links(pkg)?))
    }

    /// What the previous translations have where the source is as it was.
    fn unchanged<T: Clone + PartialEq>(
        &self,
        story: &Story,
        old: &HashMap<String, Pairs<T>>,
        now: &[T],
    ) -> Vec<Option<T>> {
        let mut out = vec![None; now.len()];
        let Some(old) = old.get(story.part()) else {
            return out;
        };
        for (i, j) in self.places(story.part(), &story.texts()) {
            if let (Some((source, to)), Some(now)) = (old.get(i), now.get(j)) {
                if source == now {
                    out[j].clone_from(to);
                }
            }
        }
        out
    }

    /// Which of the previous paragraphs of `part` are those of `texts`.
    fn places(&self, part: &str, texts: &[String]) -> Vec<(usize, usize)> {
        let mut same = Vec::new();
        if let Some(old) = self.parts.get(part) {
            let keys = |texts: &mut dyn Iterator<Item = &String>| -> Vec<Option<String>> {
                texts.map(|t| Some(t.clone())).collect()
            };
            let old_keys = keys(&mut old.iter().map(|(text, _)| text));
            let new_keys = keys(&mut texts.iter());
            let all = vec![(0..old.len(), 0..texts.len())];
            for (from, to) in divide(all, &old_keys, &new_keys, &mut same) {
                let mut next = from.start;
                for j in to {
                    let equal = (next..from.end).find(|&i| old_keys[i] == new_keys[j]);
                    if let Some(i) = equal {
                        same.push((i, j));
                        next = i + 1;
                    }
                }
            }
        }
        same
    }
}

fn without_translation<T>(all: Vec<T>) -> Pairs<T> {
    all.into_iter().map(|one| (one, None)).collect()
}

/// Which text belongs to which translation. The texts after those with an entry in
/// `ids` are descriptions. Empty ones do not count: some programs drop them.
fn pairs(
    texts: &[String],
    ids: &[Option<String>],
    translated: &[String],
    translated_ids: &[Option<String>],
) -> Vec<(usize, usize)> {
    let filled = |texts: &[String]| -> Vec<usize> {
        let all = 0..texts.len();
        all.filter(|&i| !texts[i].trim().is_empty()).collect()
    };
    let (places, translated_places) = (filled(texts), filled(translated));
    let pick = |ids: &[Option<String>], places: &[usize]| -> Vec<Option<String>> {
        let ids = places.iter().map_while(|&i| ids.get(i).cloned());
        ids.collect()
    };
    let (ids, translated_ids) = (
        &pick(ids, &places),
        &pick(translated_ids, &translated_places),
    );

    let mut out = Vec::new();
    let paragraphs = (0..ids.len(), 0..translated_ids.len());
    let mut sections = divide(vec![paragraphs], ids, translated_ids, &mut out);
    sections.push((
        ids.len()..places.len(),
        translated_ids.len()..translated_places.len(),
    ));
    let keys = |texts: &[String], places: &[usize]| -> Vec<Option<String>> {
        let digits = places.iter().map(|&i| digits(&texts[i]));
        digits.map(|d| (d.len() > 1).then_some(d)).collect()
    };
    let sections = divide(
        sections,
        &keys(texts, &places),
        &keys(translated, &translated_places),
        &mut out,
    );
    let size = |texts: &[String]| {
        texts
            .iter()
            .map(|t| t.trim().chars().count())
            .sum::<usize>()
    };
    let ratio = size(translated).max(1) as f64 / size(texts).max(1) as f64;
    for (from, to) in sections {
        let source: Vec<&str> = from.clone().map(|i| &*texts[places[i]]).collect();
        let translation = to.clone().map(|j| &*translated[translated_places[j]]);
        let certain = certain_pairs(&source, &translation.collect::<Vec<_>>(), ratio);
        // As many texts can also mean that one was added and one removed.
        if from.len() == to.len() && certain.iter().all(|(i, j)| i == j) {
            out.extend(from.zip(to));
        } else {
            let pairs = certain.into_iter();
            out.extend(pairs.map(|(i, j)| (from.start + i, to.start + j)));
        }
    }
    let out = out.into_iter();
    out.map(|(i, j)| (places[i], translated_places[j]))
        .collect()
}

fn digits(text: &str) -> String {
    text.chars().filter_map(numbers::digit).collect()
}

/// The digits of the first number, for example "12" of "Table 1.2: In 2024".
fn first_number(text: &str) -> String {
    let is_digit = |c: char| numbers::digit(c).is_some();
    let number = &text[text.find(is_digit).unwrap_or(text.len())..];
    let is_inside = |c: char| is_digit(c) || matches!(c, '.' | ',' | '-' | '–');
    let end = number.find(|c| !is_inside(c)).unwrap_or(number.len());
    digits(&number[..end])
}

/// Divide the sections at the keys that both lists have once in them, and add these
/// places to `found`. Places that would change the order do not count.
fn divide<K: Eq + Hash>(
    sections: Vec<Section>,
    a: &[Option<K>],
    b: &[Option<K>],
    found: &mut Vec<(usize, usize)>,
) -> Vec<Section> {
    let mut out = Vec::new();
    for (from, to) in sections {
        let places = singles(b, to.clone());
        let mut same: Vec<(usize, usize)> = singles(a, from.clone())
            .into_iter()
            .filter_map(|(key, i)| Some((i, *places.get(key)?)))
            .collect();
        same.sort_unstable();
        let mut start = (from.start, to.start);
        for (i, j) in longest_rising(&same) {
            out.push((start.0..i, start.1..j));
            found.push((i, j));
            start = (i + 1, j + 1);
        }
        out.push((start.0..from.end, start.1..to.end));
    }
    out
}

/// The places of the keys that are only once in `range`.
fn singles<K: Eq + Hash>(keys: &[Option<K>], range: Range<usize>) -> HashMap<&K, usize> {
    let mut places: HashMap<&K, Option<usize>> = HashMap::new();
    for i in range {
        if let Some(key) = &keys[i] {
            let place = places.entry(key);
            place.and_modify(|p| *p = None).or_insert(Some(i));
        }
    }
    let single = places.into_iter();
    single
        .filter_map(|(key, place)| Some((key, place?)))
        .collect()
}

/// The longest selection of `pairs`, which are sorted by the first number, in which
/// the second numbers rise.
fn longest_rising(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    // For each length the pair with the smallest end, and for each pair the one before.
    let mut ends: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = Vec::new();
    for (i, pair) in pairs.iter().enumerate() {
        let len = ends.partition_point(|&e| pairs[e].1 < pair.1);
        before.push(len.checked_sub(1).map(|l| ends[l]));
        match ends.get_mut(len) {
            Some(end) => *end = i,
            None => ends.push(i),
        }
    }
    let mut out = Vec::new();
    let mut at = ends.last().copied();
    while let Some(i) = at {
        out.push(pairs[i]);
        at = before[i];
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crisp_docx_core::ns::PART_DOCUMENT;

    /// A document; `7|text` is a paragraph with the id 7.
    fn package(paragraphs: &[&str]) -> Package {
        let mut body = String::new();
        for p in paragraphs {
            body += &match p.split_once("|") {
                Some((id, text)) => {
                    format!("<w:p w14:paraId=\"{id}\"><w:r><w:t>{text}</w:t></w:r></w:p>")
                }
                None => format!("<w:p><w:r><w:t>{p}</w:t></w:r></w:p>"),
            };
        }
        let mut pkg = Package::new();
        let xml = format!("<w:document><w:body>{body}</w:body></w:document>");
        pkg.set_part(PART_DOCUMENT, xml.into_bytes());
        pkg
    }

    /// The translations of `now`; `-` for those that go to the model.
    fn kept(source: &[&str], translation: &[&str], now: &[&str]) -> Vec<String> {
        let previous = Previous::read(&package(source), &package(translation)).unwrap();
        let now: Vec<String> = now.iter().map(|t| t.to_string()).collect();
        let kept = previous.translations(PART_DOCUMENT, &now).into_iter();
        kept.map(|t| t.unwrap_or("-".into())).collect()
    }

    #[test]
    fn unchanged_paragraphs_keep_their_translation() {
        let source = ["One", "Two", "Three", ""];
        let translation = ["Eins", "Zwei", "Drei", ""];
        let now = ["Three", "One", "Two and a half", "Two"];
        assert_eq!(
            kept(&source, &translation, &now),
            ["Drei", "Eins", "-", "Zwei"]
        );
    }

    #[test]
    fn equal_texts_keep_the_translation_of_their_place() {
        let source = ["Start", "Bank", "Money", "Bank", "Bank", "River"];
        let translation = ["Anfang", "Bank", "Geld", "Ufer", "Ufer", "Fluss"];
        let now = ["Start", "Bank", "New", "Money", "Bank", "River", "Bank"];
        assert_eq!(
            kept(&source, &translation, &now),
            ["Anfang", "Bank", "-", "Geld", "Ufer", "Fluss", "Ufer"]
        );
    }

    #[test]
    fn paragraphs_were_added_to_the_translation() {
        // By the ids.
        let source = ["1|One", "2|Two", "3|Three"];
        let translation = ["1|Eins", "9|Anmerkung", "2|Zwei", "3|Drei"];
        assert_eq!(
            kept(&source, &translation, &["One", "Two", "Three"]),
            ["Eins", "Zwei", "Drei"]
        );
        // Some programs leave out empty paragraphs.
        assert_eq!(
            kept(&["One", "", "Two", ""], &["Eins", "Zwei"], &["Two"]),
            ["Zwei"]
        );
        // By the numbers: only "One" and "Two" are uncertain.
        let source = ["One", "Two", "In 2024", "Three"];
        let translation = ["Eins", "Note", "Zwei", "Im Jahr 2024", "Drei"];
        assert_eq!(
            kept(&source, &translation, &["One", "Two", "In 2024", "Three"]),
            ["-", "-", "Im Jahr 2024", "Drei"]
        );
        let previous = Previous::read(&package(&source), &package(&translation)).unwrap();
        assert_eq!(previous.unmatched, 2);
    }

    #[test]
    fn emphasis_of_the_previous_translation() {
        let bold = |text: &str| format!("</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>{text}");
        let source = ["One red house", "Two", "Three"];
        let translation = [&*format!("Ein {}", bold("rotes")), "Zwei", "Drei"];
        let previous = Previous::read(&package(&source), &package(&translation)).unwrap();
        let emphasis = |now: &[&str]| {
            let story = Story::open(&package(now), PART_DOCUMENT).unwrap();
            previous.emphasis(&story)
        };
        let found = emphasis(&["Zero", source[0], "Two"]);
        assert!(found[0].is_none() && !found[1].as_ref().unwrap().is_even());
        assert!(found[2].as_ref().unwrap().is_even());
        // The author has emphasized something since then.
        assert!(emphasis(&[&format!("One {}", bold("red house"))])[0].is_none());
    }

    #[test]
    fn links_of_the_previous_translation() {
        let link = |text: &str, to: &str| {
            format!("</w:t></w:r><w:hyperlink w:anchor=\"{to}\"><w:r><w:t>{text}</w:t></w:r></w:hyperlink><w:r><w:t>")
        };
        let source = [&*format!("See {}", link("there", "a")), "Two"];
        let translation = [&*format!("Siehe {}", link("dort", "b")), "Zwei"];
        let previous = Previous::read(&package(&source), &package(&translation)).unwrap();
        let links = |now: &[&str]| {
            let pkg = package(now);
            let story = Story::open(&pkg, PART_DOCUMENT).unwrap();
            previous.links(&story, &pkg).unwrap()
        };
        let found = links(&["Zero", source[0], "Two"]);
        assert!(found[0].is_none() && !found[1].as_ref().unwrap().is_empty());
        assert!(found[2].as_ref().unwrap().is_empty());
        // The author has changed the link since then.
        assert!(links(&[&format!("See {}", link("there", "c"))])[0].is_none());
    }

    #[test]
    fn untranslated_texts_are_not_kept() {
        let long = "this paragraph was left as it was because the service failed";
        assert_eq!(
            kept(&["One", long], &["Eins", long], &[long, "One"]),
            ["-", "Eins"]
        );
        assert_eq!(kept(&["One", "Two"], &["One", "Two"], &["One"]), ["-"]);
        assert_eq!(kept(&["One", "Two"], &["", "Zwei"], &["One"]), ["-"]);
        let broken = "Abbildung Error: Reference source not found.1 Ziele 2001";
        for figure in ["Figure 0.1", "Figure 0.1\tGoals", "Figure 0.1: Goals"] {
            assert_eq!(kept(&[figure, "Two"], &[broken, "Zwei"], &[figure]), ["-"]);
            assert_eq!(kept(&[figure], &["Bild 0.1"], &[figure]), ["Bild 0.1"]);
        }
    }

    #[test]
    fn changed_paragraphs_get_their_previous_version() {
        let source = ["All rents rose in 2012.", "Water is free."];
        let translation = ["Alle Mieten stiegen 2012.", "Wasser ist frei."];
        let previous = Previous::read(&package(&source), &package(&translation)).unwrap();
        let find = |text| previous.examples().find(text);
        assert_eq!(
            find("Some rents rose in 2012."),
            Some((source[0], translation[0]))
        );
        assert_eq!(find("Some rents fell again."), None);
    }

    #[test]
    fn the_longest_selection_in_order() {
        assert_eq!(
            longest_rising(&[(0, 4), (1, 0), (2, 1), (3, 5), (4, 2)]),
            [(1, 0), (2, 1), (4, 2)]
        );
        assert_eq!(longest_rising(&[]), []);
    }
}
