//! The sentences of a text, and translating them one at a time.

use std::ops::Range;

const BEFORE_NAMES: [&str; 12] = [
    "Prof", "Mrs", "Messrs", "Rev", "Hon", "Gen", "Capt", "Gov", "Sen", "Mme", "vgl", "bzw",
];
const BEFORE_NUMBERS: [&str; 16] = [
    "Fig", "fig", "Figs", "figs", "Vol", "vol", "Nos", "nos", "Chap", "chap", "Sec", "Abb", "Tab",
    "Abs", "Art", "Kap",
];

/// Short words with a vowel that are not at the end of a sentence, but abbreviations or
/// numbers.
const SHORT: [&str; 19] = [
    "al", "ca", "co", "ed", "éd", "eg", "ep", "ev", "ex", "ib", "id", "ie", "op", "ii", "iv", "vi",
    "ix", "xi", "ud",
];

/// Whether this is a word such as "it" or "zu", which is often the last of a sentence.
fn is_short_word(word: &str, before_number: bool) -> bool {
    let is_vowel = |c| "aeiouyäöüàáèéìíòóùúâêîôû".contains(c);
    word.chars().count() == 2
        && word.chars().all(char::is_lowercase)
        && word.contains(is_vowel)
        && !SHORT.contains(&word)
        && !(word == "no" && before_number)
}

/// The sentences of a text, without the space around them. A full stop after a short
/// word or number is taken for a part of it, as in "No. 2", "I.P." or "12. Mai", and so
/// is one after a common abbreviation, as in "Prof. Lee" or "Fig. 3". It does end the
/// sentence after a word such as "it" or "so".
pub fn sentences(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut add = |start: usize, end: usize| {
        let part = &text[start..end];
        let from = start + part.len() - part.trim_start().len();
        let to = from + part.trim().len();
        if from < to {
            out.push(from..to);
        }
    };
    for (at, mark) in text.char_indices() {
        let after = &text[at + mark.len_utf8()..];
        let rest = after.trim_start_matches(['"', '\'', '”', '“', '’', '»', '«', ')', ']']);
        let begins = |c: char| !c.is_lowercase() && c != '–' && c != '-';
        let is_end = match mark {
            '。' | '！' | '？' => true,
            '.' | '!' | '?' | '؟' | '…' | '।' | '۔' => {
                let word = text[start..at]
                    .rsplit(|c: char| !c.is_alphanumeric())
                    .next()
                    .unwrap_or_default();
                let number = rest.trim_start().starts_with(|c: char| c.is_numeric());
                let is_short =
                    (1..3).contains(&word.chars().count()) && !is_short_word(word, number);
                let is_abbreviation =
                    BEFORE_NAMES.contains(&word) || number && BEFORE_NUMBERS.contains(&word);
                !(mark == '.' && (is_short || is_abbreviation))
                    && rest.starts_with(char::is_whitespace)
                    && rest.trim_start().starts_with(begins)
            }
            _ => false,
        };
        if is_end {
            let end = text.len() - rest.len();
            add(start, end);
            start = end;
        }
    }
    add(start, text.len());
    out
}

/// Translate each sentence of each line of `text` with `model`, which is for models that
/// know single sentences only: with several they leave some out. `target` is the code of
/// the language.
#[cfg(any(feature = "nmt", test))]
pub(crate) fn one_by_one<E>(
    text: &str,
    target: &str,
    mut model: impl FnMut(&str) -> Result<String, E>,
) -> Result<String, E> {
    let spaced = !matches!(target, "zh" | "ja");
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        let mut end = 0;
        for (i, sentence) in sentences(line).into_iter().enumerate() {
            let gap = &line[end..sentence.start];
            // Chinese and Japanese have no space between sentences.
            match (i > 0 && gap.trim_matches(' ').is_empty(), spaced) {
                (true, true) if gap.is_empty() => out.push(' '),
                (true, false) => {}
                _ => out.push_str(gap),
            }
            end = sentence.end;
            let sentence = &line[sentence];
            if sentence.contains(char::is_alphanumeric) {
                out.push_str(model(sentence)?.trim());
            } else {
                out.push_str(sentence);
            }
        }
        out.push_str(&line[end..]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_of_a_text() {
        let of = |text: &str| -> Vec<String> {
            let ranges = sentences(text).into_iter();
            ranges.map(|r| text[r].to_string()).collect()
        };
        assert_eq!(
            of(" See No. 2 of I.P. (IHRU). “Really?” Yes, on the 12. May 2012. End"),
            [
                "See No. 2 of I.P. (IHRU).",
                "“Really?”",
                "Yes, on the 12. May 2012.",
                "End"
            ]
        );
        assert_eq!(of("水是人权。住房也是。"), ["水是人权。", "住房也是。"]);
        assert_eq!(of("बारिश हुई। हम घर गए।").len(), 2);
        assert_eq!(
            of("Ask Prof. Lee. See Fig. 3 of vol. 2 again. It is a fig. Eat it."),
            [
                "Ask Prof. Lee.",
                "See Fig. 3 of vol. 2 again.",
                "It is a fig.",
                "Eat it."
            ]
        );
        assert_eq!(
            of("Look at it. We do so. Mach es zu. Und dann?"),
            ["Look at it.", "We do so.", "Mach es zu.", "Und dann?"]
        );
        for one in [
            "Lee et al. 2012",
            "Item no. 5",
            "As in ch. 4",
            "Ab ca. 1900",
        ] {
            assert_eq!(of(one), [one]);
        }
        assert_eq!(of("  "), Vec::<String>::new());
    }

    #[test]
    fn a_model_gets_one_sentence_at_a_time() {
        let run = |text: &str, target: &str| {
            let mut asked = Vec::new();
            let out = one_by_one(text, target, |sentence| {
                asked.push(sentence.to_string());
                Ok::<_, ()>(format!("<{sentence}>\n"))
            });
            (out.unwrap(), asked.len())
        };
        assert_eq!(
            run("One. Two?  Three", "de"),
            ("<One.> <Two?>  <Three>".into(), 3)
        );
        assert_eq!(run("一。二。", "de"), ("<一。> <二。>".into(), 2));
        assert_eq!(run("One. Two.", "ja"), ("<One.><Two.>".into(), 2));
        // Lines stay lines, and marks alone are not for the model.
        assert_eq!(run(" A\nB. – \n", "de"), (" <A>\n<B. –> \n".into(), 2));
        assert_eq!(run("…", "de"), ("…".into(), 0));
        assert_eq!(run("", "de"), ("".into(), 0));
        assert!(one_by_one("One. Two.", "de", |_| Err::<String, _>("no")).is_err());
    }
}
