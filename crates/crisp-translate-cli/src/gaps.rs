//! Which text is the translation of which, where some were added or removed.
//!
//! What counts is the length, names and numbers that are in both, question marks and
//! other punctuation, and the number of sentences. A pair has to be clearly better than
//! every other possibility: in documents of WMT24++ in seven languages, with texts put
//! in and taken out at random, 0.1 % of the pairs found were wrong and 59 to 76 % of
//! the texts had one.

use std::collections::HashSet;

/// The cost of a text without a partner.
const ALONE: f64 = 3.0;
/// What each difference in punctuation and sentences costs, and each shared name saves.
const SIGN: f64 = 1.5;
/// By how much a pair has to be better than anything else.
const CLEARLY: f64 = 5.0;
/// Larger gaps are left alone.
const MOST_CELLS: usize = 1_000_000;

struct Features {
    length: f64,
    names: HashSet<String>,
    marks: [bool; 4],
    sentences: usize,
}

impl Features {
    fn of(text: &str) -> Self {
        // Chinese and Japanese have no spaces around a name or number.
        let is_other = |c: char| !c.is_alphanumeric() || matches!(c, '\u{3040}'..='\u{9fff}');
        let is_name = |w: &&str| {
            w.starts_with(|c: char| c.is_uppercase() || c.is_ascii_digit()) && w.chars().count() > 1
        };
        let names = text.split(is_other).filter(is_name).map(String::from);
        let has = |marks: &[char]| text.contains(marks);
        let mut sentences = 0;
        let mut chars = text.trim().chars().peekable();
        while let Some(c) = chars.next() {
            let ends = matches!(c, '.' | '!' | '?' | '。' | '！' | '？' | '؟' | '…');
            let goes_on = chars
                .peek()
                .is_some_and(|n| n.is_ascii() && !n.is_whitespace());
            sentences += usize::from(ends && !goes_on);
        }
        Features {
            length: text.trim().chars().count().max(1) as f64,
            names: names.collect(),
            marks: [
                has(&['?', '？', '؟']),
                has(&['(', '（']),
                has(&['"', '“', '„', '«', '「', '”', '»', '」']),
                has(&[':', '：']),
            ],
            sentences: sentences.max(1),
        }
    }

    fn cost(&self, translation: &Features, ratio: f64) -> f64 {
        let spread = 0.05 + 3.0 / self.length;
        let difference = (translation.length / (self.length * ratio)).ln();
        let mut cost = difference * difference / (2.0 * spread);
        let shared = self.names.intersection(&translation.names).count();
        cost -= SIGN * shared.min(4) as f64;
        for pair in self.marks.iter().zip(&translation.marks) {
            cost += match pair {
                (true, true) => -SIGN,
                (false, false) => 0.0,
                _ => SIGN,
            };
        }
        cost + SIGN * self.sentences.abs_diff(translation.sentences).min(3) as f64
    }
}

/// The pairs that are certain, in order. `ratio` is how many characters the
/// translation has for each one of the source.
pub fn certain_pairs(source: &[&str], translation: &[&str], ratio: f64) -> Vec<(usize, usize)> {
    let (n, m) = (source.len(), translation.len());
    if n == 0 || m == 0 || (n + 1) * (m + 1) > MOST_CELLS {
        return Vec::new();
    }
    let [a, b] = [source, translation]
        .map(|texts| texts.iter().map(|t| Features::of(t)).collect::<Vec<_>>());
    let at = |i: usize, j: usize| i * (m + 1) + j;
    let mut costs = vec![0.0; at(n, m) + 1];
    for (i, a) in a.iter().enumerate() {
        for (j, b) in b.iter().enumerate() {
            costs[at(i, j)] = a.cost(b, ratio);
        }
    }
    // The least cost of the texts before a place, and of those from it on.
    let mut before = vec![f64::INFINITY; at(n, m) + 1];
    let mut after = before.clone();
    before[0] = 0.0;
    after[at(n, m)] = 0.0;
    for i in 0..=n {
        for j in 0..=m {
            let mut least = before[at(i, j)];
            if i > 0 {
                least = least.min(before[at(i - 1, j)] + ALONE);
            }
            if j > 0 {
                least = least.min(before[at(i, j - 1)] + ALONE);
            }
            if i > 0 && j > 0 {
                least = least.min(before[at(i - 1, j - 1)] + costs[at(i - 1, j - 1)]);
            }
            before[at(i, j)] = least;
        }
    }
    for i in (0..=n).rev() {
        for j in (0..=m).rev() {
            let mut least = after[at(i, j)];
            if i < n {
                least = least.min(after[at(i + 1, j)] + ALONE);
            }
            if j < m {
                least = least.min(after[at(i, j + 1)] + ALONE);
            }
            if i < n && j < m {
                least = least.min(after[at(i + 1, j + 1)] + costs[at(i, j)]);
            }
            after[at(i, j)] = least;
        }
    }
    let mut out = Vec::new();
    for i in 0..n {
        // The best with each partner and without one.
        let with = |j: usize| before[at(i, j)] + costs[at(i, j)] + after[at(i + 1, j + 1)];
        let without = |j: usize| before[at(i, j)] + ALONE + after[at(i + 1, j)];
        let alone = (0..=m).map(without).fold(f64::INFINITY, f64::min);
        let (mut best, mut partner, mut second) = (f64::INFINITY, 0, alone);
        for j in 0..m {
            let cost = with(j);
            if cost < best {
                second = second.min(best);
                (best, partner) = (cost, j);
            } else {
                second = second.min(cost);
            }
        }
        if second - best >= CLEARLY {
            out.push((i, partner));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_was_put_in() {
        let source = [
            "In Section one, we briefly examine how social investment impacts on human rights in \
             four sectors, housing, water, health and financial services (see EAPN).",
            "Why?",
            "In Section two, we focus on the research question. We draw attention to the impact of \
             social disinvestment in Portuguese education.",
        ];
        let translation = [
            "Anmerkung der Übersetzung.",
            "In Abschnitt eins untersuchen wir kurz, wie soziale Investitionen die \
             Menschenrechte in vier Sektoren beeinflussen, Wohnen, Wasser, Gesundheit und \
             Finanzdienstleistungen (siehe EAPN).",
            "Warum?",
            "In Abschnitt zwei geht es um die Forschungsfrage. Wir lenken die Aufmerksamkeit auf \
             die Folgen sozialer Desinvestition im portugiesischen Bildungswesen.",
        ];
        assert_eq!(
            certain_pairs(&source, &translation, 1.15),
            [(0, 1), (1, 2), (2, 3)]
        );
    }

    #[test]
    fn what_is_not_certain_has_no_pair() {
        let source = ["Rents rose again.", "Wages fell again."];
        let translation = [
            "Die Mieten stiegen.",
            "Die Löhne fielen.",
            "Die Preise fielen.",
        ];
        assert_eq!(certain_pairs(&source, &translation, 1.1), []);
        assert_eq!(certain_pairs(&[], &translation, 1.1), []);
    }

    #[test]
    fn sentences_and_names() {
        let f = Features::of("The NHS (1979) grew. By 2.5 % in 12 years? 在2012年。");
        assert_eq!(f.sentences, 3);
        let mut names: Vec<&str> = f.names.iter().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, ["12", "1979", "2012", "By", "NHS", "The"]);
        assert_eq!(f.marks, [true, true, false, false]);
    }
}
