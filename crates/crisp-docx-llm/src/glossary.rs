//! Terms with a fixed translation.

use std::sync::Arc;

/// Terms and what they are called in the target language. Cheap to clone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Glossary {
    /// The longest first, so that "human right" does not count in "human rights law".
    terms: Arc<Vec<Term>>,
}

/// One entry of a [`Glossary`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    /// The term in the source language.
    pub source: String,
    /// Its translation; the same as `source` if it has to stay as it is.
    pub target: String,
}

impl Glossary {
    /// Read a list with one term per line: the term, a tab or `=`, and its
    /// translation. A term alone stays as it is. Empty lines and lines that begin
    /// with `#` are left out. The error says what is wrong in which line.
    pub fn parse(list: &str) -> Result<Self, String> {
        let mut terms: Vec<Term> = Vec::new();
        let lines = list.trim_start_matches('\u{feff}').lines();
        for (i, line) in lines.enumerate() {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let pair = line.split_once('\t').or_else(|| line.split_once('='));
            let (source, target) = pair.unwrap_or((line, ""));
            let one_space = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
            let (source, target) = (one_space(source), one_space(target));
            if source.is_empty() {
                return Err(format!("line {}: a translation without a term", i + 1));
            }
            let term = Term {
                target: if target.is_empty() {
                    source.clone()
                } else {
                    target
                },
                source,
            };
            match terms.iter().find(|t| t.source == term.source) {
                Some(old) if old.target != term.target => {
                    return Err(format!(
                        "line {}: {:?} is already {:?}",
                        i + 1,
                        term.source,
                        old.target
                    ));
                }
                Some(_) => {}
                None => terms.push(term),
            }
        }
        terms.sort_by_key(|t| std::cmp::Reverse(t.source.chars().count()));
        Ok(Glossary {
            terms: Arc::new(terms),
        })
    }

    /// All terms.
    pub fn terms(&self) -> &[Term] {
        &self.terms
    }

    /// The terms that occur in `text` as whole words. Capitals do not matter,
    /// except in abbreviations: "WHO" is not "who".
    pub fn terms_in(&self, text: &str) -> Vec<&Term> {
        if self.terms.is_empty() {
            return Vec::new();
        }
        let chars: Vec<char> = text.chars().collect();
        let mut taken = vec![false; chars.len()];
        let mut found = Vec::new();
        for term in self.terms.iter() {
            let wanted: Vec<char> = term.source.chars().collect();
            let exact = is_abbreviation(&term.source);
            let mut is_found = false;
            for at in 0..(chars.len() + 1).saturating_sub(wanted.len()) {
                let end = at + wanted.len();
                let fits = !taken[at..end].contains(&true)
                    && chars[at..end].iter().zip(&wanted).all(|(&a, &b)| {
                        a == b
                            || a.is_whitespace() && b == ' '
                            || !exact && a.to_lowercase().eq(b.to_lowercase())
                    })
                    && !(at > 0 && is_joined(chars[at - 1], chars[at]))
                    && !(end < chars.len() && is_joined(chars[end - 1], chars[end]));
                if fits {
                    taken[at..end].fill(true);
                    is_found = true;
                }
            }
            if is_found {
                found.push(term);
            }
        }
        found
    }

    /// The translation of a text that is a term and nothing else.
    pub fn translate(&self, text: &str) -> Option<String> {
        let term = match self.terms_in(text).as_slice() {
            [term] if term.source.chars().count() == text.trim().chars().count() => *term,
            _ => return None,
        };
        let starts_big = |s: &str| s.trim().starts_with(char::is_uppercase);
        let mut target = term.target.clone();
        // A heading "Housing" for the term "housing".
        if starts_big(text) && !starts_big(&term.source) {
            if let Some(first) = target.chars().next() {
                target.replace_range(..first.len_utf8(), &first.to_uppercase().to_string());
            }
        }
        Some(target)
    }

    /// The terms in `text` that `translation` does not use. Other endings of
    /// their words count as used.
    pub fn unused(&self, text: &str, translation: &str) -> Vec<&Term> {
        let mut terms = self.terms_in(text);
        if !terms.is_empty() {
            let translation = translation.to_lowercase();
            terms.retain(|term| {
                let mut words = term.target.split_whitespace();
                !words.all(|word| translation.contains(&stem(word)))
            });
        }
        terms
    }
}

/// A word without what its last letters can change to.
fn stem(word: &str) -> String {
    let chars: Vec<char> = word.to_lowercase().chars().collect();
    let len = match chars.len() {
        0..=3 => chars.len(),
        4..=6 => chars.len() - 1,
        n => n - 2,
    };
    chars[..len].iter().collect()
}

fn is_abbreviation(term: &str) -> bool {
    let mut letters = term.chars().filter(|c| c.is_alphabetic());
    letters.clone().count() > 1 && letters.all(char::is_uppercase)
}

/// Whether two characters can be in the same word, so that no term ends between
/// them. Chinese, Japanese and Thai have no spaces, so nothing is known there.
fn is_joined(a: char, b: char) -> bool {
    let spaced = |c: char| {
        c.is_alphanumeric()
            && !matches!(c, '\u{e00}'..='\u{eff}' | '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
    };
    spaced(a) && spaced(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found<'a>(glossary: &'a Glossary, text: &str) -> Vec<&'a str> {
        let terms = glossary.terms_in(text);
        terms.iter().map(|t| t.source.as_str()).collect()
    }

    #[test]
    fn lists() {
        let g = Glossary::parse("\u{feff}# Terms\r\ncat\tKatze\r\n\n big  dog = Hund\nRe-InVEST\n")
            .unwrap();
        let terms: Vec<(&str, &str)> = g
            .terms()
            .iter()
            .map(|t| (t.source.as_str(), t.target.as_str()))
            .collect();
        assert_eq!(
            terms,
            [
                ("Re-InVEST", "Re-InVEST"),
                ("big dog", "Hund"),
                ("cat", "Katze")
            ]
        );
        assert!(Glossary::parse("cat\tKatze\ncat\tKatze").is_ok());
        let err = Glossary::parse("cat\tKatze\n\ncat\tKater").unwrap_err();
        assert!(err.contains("line 3") && err.contains("Katze"), "{err}");
        assert!(Glossary::parse("\tKatze").unwrap_err().contains("line 1"));
    }

    #[test]
    fn terms_are_whole_words() {
        let g =
            Glossary::parse("right=Recht\nhuman right=Menschenrecht\nWHO\n能力=Fähigkeit").unwrap();
        assert_eq!(found(&g, "A Human\u{a0}Right."), ["human right"]);
        assert_eq!(found(&g, "human right, right?"), ["human right", "right"]);
        assert_eq!(found(&g, "Human rights are bright"), Vec::<&str>::new());
        assert_eq!(found(&g, "who?"), Vec::<&str>::new());
        assert_eq!(found(&g, "(WHO)"), ["WHO"]);
        assert_eq!(found(&g, "基本能力方法"), ["能力"]);
        assert_eq!(found(&g, ""), Vec::<&str>::new());
        assert_eq!(found(&Glossary::default(), "right"), Vec::<&str>::new());
    }

    #[test]
    fn a_term_alone_needs_no_model() {
        let g = Glossary::parse("housing=öffentliches Wohnen\nEU=UE").unwrap();
        assert_eq!(g.translate("housing").unwrap(), "öffentliches Wohnen");
        assert_eq!(g.translate("Housing ").unwrap(), "Öffentliches Wohnen");
        assert_eq!(g.translate("EU").unwrap(), "UE");
        assert_eq!(g.translate("Housing?"), None);
        assert_eq!(g.translate("EU housing"), None);
    }

    #[test]
    fn other_endings_count_as_used() {
        let g = Glossary::parse("capability approach=Befähigungsansatz\nEU").unwrap();
        let text = "The capability approach of the EU";
        assert!(g.unused(text, "Des Befähigungsansatzes der EU").is_empty());
        let unused = g.unused(text, "Der Ansatz der EU");
        assert_eq!(unused[0].source, "capability approach");
        assert!(g.unused("Another text", "Ein Text").is_empty());
    }
}
