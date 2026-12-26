//! What models write around a translation although they are asked not to.

/// Words that begin a comment after the translation, in lower case.
const NOTES: [&str; 12] = [
    "note",
    "notes",
    "translator's note",
    "translation note",
    "explanation",
    "let me know",
    "i hope",
    "please let me know",
    "hinweis",
    "anmerkung",
    "remarque",
    "nota",
];
const QUOTES: [(char, char); 6] = [
    ('"', '"'),
    ('“', '”'),
    ('„', '“'),
    ('«', '»'),
    ('»', '«'),
    ('「', '」'),
];

/// The number of lines with text in `translation` beyond those of `text`.
pub fn added_lines(text: &str, translation: &str) -> usize {
    let lines = |s: &str| s.lines().filter(|line| !line.trim().is_empty()).count();
    lines(translation).saturating_sub(lines(text))
}

/// `answer` without an introduction such as "Here is the translation:", without notes at
/// the end, and without marks around it. Nothing goes that could be from `text`.
/// `language` is the name of the target language.
pub(crate) fn without_comments(text: &str, answer: &str, language: &str) -> String {
    let mut out = answer.trim();
    // Some models repeat the marks of the prompt, and write notes after them.
    for (start, end) in [("<text>", "</text>"), ("<checked>", "</checked>")] {
        if !text.contains(start) && !text.contains(end) {
            let bare = out.split_once(start).map_or(out, |(_, rest)| rest);
            out = bare.split_once(end).map_or(bare, |(bare, _)| bare).trim();
        }
    }
    out = without_introduction(text, out, language);
    out = without_notes(text, out);
    without_marks(text, out).to_string()
}

fn without_introduction<'a>(text: &str, out: &'a str, language: &str) -> &'a str {
    let first = out.lines().next().unwrap_or_default();
    let Some(at) = first.find([':', '：']) else {
        return out;
    };
    let mark = first[at..].chars().next().map_or(0, char::len_utf8);
    let rest = out[at + mark..].trim_start_matches(['*', '_']).trim_start();
    if rest.is_empty() || first[..at].chars().count() > 100 {
        return out;
    }
    let intro = first[..at]
        .trim_matches(['*', '_', '#', ' '])
        .to_lowercase();
    let text_has_one = text.contains([':', '：']);
    let ends_line = first[at + mark..].trim_matches(['*', '_', ' ']).is_empty();
    let names_it = [
        "here is",
        "here's",
        "here’s",
        "sure",
        "certainly",
        "of course",
    ]
    .iter()
    .any(|start| intro.starts_with(start))
        && intro.contains("translat");
    let is_label = intro == "translation"
        || intro == language.to_lowercase()
        || intro == format!("{} translation", language.to_lowercase());
    let on_its_line = ends_line && added_lines(text, out) > 0;
    let from_text = text.to_lowercase().contains("translat");
    if (names_it || is_label) && !from_text && (!text_has_one || on_its_line)
        || on_its_line && !text_has_one
    {
        rest
    } else {
        out
    }
}

fn without_notes<'a>(text: &str, out: &'a str) -> &'a str {
    let is_note = |part: &str| {
        let part = part
            .trim_start_matches(['(', '[', '*', '_', ' ', '-'])
            .to_lowercase();
        NOTES.iter().any(|note| {
            let rest = part.strip_prefix(note);
            // "Note:", but not "Noteworthy" or "Nota bene".
            let is_label = |rest: &str| rest.trim_start_matches('*').starts_with([':', '：']);
            rest.is_some_and(|rest| is_label(rest) || note.contains(' ') && rest.starts_with(' '))
        })
    };
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    if lines.clone().any(is_note) || out.lines().next().is_some_and(is_note) {
        return out;
    }
    if added_lines(text, out) > 0 {
        let mut at = 0;
        for line in out.split_inclusive('\n') {
            if is_note(line) {
                return out[..at].trim_end();
            }
            at += line.len();
        }
    }
    // In the same line only in brackets, and only if the text has none.
    if out.ends_with(')') && !text.contains('(') {
        if let Some(at) = out.rfind('(').filter(|&at| is_note(&out[at..])) {
            return out[..at].trim_end();
        }
    }
    out
}

fn without_marks<'a>(text: &str, out: &'a str) -> &'a str {
    if let Some(inner) = out
        .strip_prefix("```")
        .and_then(|rest| rest.strip_suffix("```"))
    {
        // The first line can name a language.
        if let Some((_, inner)) = inner.split_once('\n') {
            if !text.contains("```") && !inner.trim().is_empty() {
                return inner.trim();
            }
        }
    }
    for mark in ["**", "__"] {
        let inner = out
            .strip_prefix(mark)
            .and_then(|rest| rest.strip_suffix(mark));
        if let Some(inner) = inner.filter(|i| !i.trim().is_empty() && !i.contains(mark)) {
            if !text.contains(mark) {
                return inner.trim();
            }
        }
    }
    let is_quote = |c: char| {
        QUOTES.iter().any(|&(a, b)| c == a || c == b) || matches!(c, '\'' | '‘' | '’' | '‚' | '『')
    };
    if !text.trim().starts_with(is_quote) && !text.trim().ends_with(is_quote) {
        for (start, end) in QUOTES {
            let inner = out
                .strip_prefix(start)
                .and_then(|rest| rest.strip_suffix(end));
            if let Some(inner) = inner.filter(|i| !i.trim().is_empty() && !i.contains([start, end]))
            {
                return inner.trim();
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_go() {
        let of = |answer: &str| without_comments("The council met.", answer, "German");
        for answer in [
            "Der Rat tagte.",
            "Here is the translation:\n\nDer Rat tagte.",
            "Here is the German translation: Der Rat tagte.",
            "Sure! Here's the translation:\nDer Rat tagte.",
            "Hier ist die Übersetzung:\n\nDer Rat tagte.",
            "**Translation:** Der Rat tagte.",
            "German: Der Rat tagte.",
            "Der Rat tagte.\n\nNote: \"Rat\" is a council.\nIt met.",
            "Der Rat tagte.\n\n**Note**: \"Rat\" is a council.",
            "Der Rat tagte.\n\nLet me know if you need more!",
            "Der Rat tagte. (Note: formal tone)",
            "\"Der Rat tagte.\"",
            "**Der Rat tagte.**",
            "```text\nDer Rat tagte.\n```",
            "<text>Der Rat tagte.</text>\n\nNote: formal tone.",
            "Here is the translation: \"Der Rat tagte.\"",
        ] {
            assert_eq!(of(answer), "Der Rat tagte.", "{answer:?}");
        }
        assert_eq!(added_lines("One.", "Eins.\n\nOder: Ein."), 1);
        assert_eq!(added_lines("One.\nTwo.", "Eins.\nZwei."), 0);
    }

    #[test]
    fn what_can_be_from_the_text_stays() {
        for (text, answer) in [
            ("\"Go,\" they said.", "„Geh“, sagten sie."),
            ("\"Go!\"", "\"Geh!\""),
            ("Note: closed on Mondays.", "Hinweis: montags geschlossen."),
            ("Closed. Note: Mondays.", "Geschlossen. Hinweis: Montag."),
            ("Closed (note: Mondays)", "Geschlossen (Hinweis: Montag)"),
            ("Three things: a, b", "Drei Dinge:\na, b"),
            ("Languages: German", "Sprachen: Deutsch"),
            (
                "Here is the translation: go",
                "Here is the translation: geh",
            ),
            ("The time is ten", "Es ist: zehn"),
            ("**bold**", "**fett**"),
            ("He said go and come", "\"Geh\" und \"komm\""),
            ("Notes", "Notes"),
            ("", ""),
            ("A:", "A:"),
        ] {
            assert_eq!(without_comments(text, answer, "German"), answer, "{text:?}");
        }
    }
}
