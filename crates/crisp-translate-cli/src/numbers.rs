//! Numbers that stand alone, as in table cells, written as the target language
//! writes them. Models do so for one cell and not for the next.

/// How a language writes numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumberFormat {
    decimal: char,
    group: char,
}

/// Goes between groups where they are spaced, so that no line ends there.
const SPACE: char = '\u{a0}';

impl NumberFormat {
    /// The format for a tag such as `de-CH`. `None` if it is not known or if the
    /// language uses other digits or groups than the ones handled here.
    pub fn of(tag: &str) -> Option<Self> {
        let mut parts = tag.split(['-', '_']);
        let language = parts.next()?.to_ascii_lowercase();
        let region = parts.next_back().unwrap_or_default().to_ascii_uppercase();
        let (decimal, group) = match (language.as_str(), region.as_str()) {
            (_, "IN" | "PK" | "BD" | "NP") | ("en", "ZA") => return None,
            ("de" | "it", "CH" | "LI") => ('.', '’'),
            (
                "es",
                "MX" | "US" | "PR" | "GT" | "HN" | "NI" | "SV" | "DO" | "PA" | "PE" | "CU" | "419",
            ) => ('.', ','),
            ("pt", "PT") => (',', SPACE),
            ("en" | "zh" | "ja" | "ko" | "th" | "he", _) => ('.', ','),
            (
                "de" | "nl" | "it" | "es" | "pt" | "da" | "id" | "tr" | "el" | "ro" | "hr" | "sl"
                | "sr" | "vi",
                _,
            ) => (',', '.'),
            (
                "fr" | "sv" | "no" | "nb" | "nn" | "fi" | "pl" | "cs" | "sk" | "ru" | "uk" | "bg"
                | "hu",
                _,
            ) => (',', SPACE),
            _ => return None,
        };
        Some(NumberFormat { decimal, group })
    }

    fn is_group(self, c: char) -> bool {
        match self.group {
            SPACE => matches!(c, ' ' | SPACE | '\u{202f}' | '\u{2009}'),
            '’' => matches!(c, '’' | '\''),
            group => c == group,
        }
    }

    /// The groups of digits and the decimals of `number`, if it is one.
    fn parse(self, number: &str) -> Option<(Vec<&str>, Option<&str>)> {
        let (whole, decimals) = match number.split_once(self.decimal) {
            Some((whole, decimals)) => (whole, Some(decimals)),
            None => (number, None),
        };
        let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if decimals.is_some_and(|d| !all_digits(d)) {
            return None;
        }
        // ".05", as in statistics.
        if whole.is_empty() && decimals.is_some() {
            return Some((Vec::new(), decimals));
        }
        let groups: Vec<&str> = whole.split(|c| self.is_group(c)).collect();
        let grouped = groups.len() == 1
            || groups[0].len() <= 3
                && !groups[0].starts_with('0')
                && groups[1..].iter().all(|g| g.len() == 3);
        (grouped && groups.iter().all(|g| all_digits(g))).then_some((groups, decimals))
    }

    fn write(self, groups: &[&str], decimals: Option<&str>) -> String {
        let mut out = groups.join(self.group.to_string().as_str());
        if let Some(decimals) = decimals {
            out.push(self.decimal);
            out.push_str(decimals);
        }
        out
    }
}

/// `text` with its numbers written as in `to`. It stays as it is if something in
/// it is no number in the format of `from`, such as a date. `None` if it is not
/// only numbers and signs, or has other digits than 0 to 9.
pub fn convert(text: &str, from: NumberFormat, to: NumberFormat) -> Option<String> {
    if text
        .chars()
        .any(|c| c.is_alphanumeric() && !c.is_ascii_digit())
    {
        return None;
    }
    let mut out = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        let len = number_len(rest, from);
        if len == 0 {
            let c = rest.chars().next()?;
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let (number, after) = rest.split_at(len);
        match from.parse(number) {
            Some((groups, decimals)) => out.push_str(&to.write(&groups, decimals)),
            None => return Some(text.to_string()),
        }
        rest = after;
    }
    Some(out)
}

/// How much of the start of `text` is one number, right or wrong: digits and
/// what stands between them without a gap.
fn number_len(text: &str, format: NumberFormat) -> usize {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let mut len = digits(text);
    loop {
        let rest = &text[len..];
        let Some(c) = rest.chars().next() else {
            return len;
        };
        let next = digits(&rest[c.len_utf8()..]);
        let joins = match c {
            '.' | ',' | '\'' | '’' => next > 0 && (len > 0 || c == format.decimal),
            // Two numbers can stand side by side: "2010 2011".
            c if format.is_group(c) => next == 3 && len > 0 && is_group_start(&text[..len], format),
            _ => false,
        };
        if !joins {
            return len;
        }
        len += c.len_utf8() + next;
    }
}

fn is_group_start(number: &str, format: NumberFormat) -> bool {
    let last = number.rsplit(|c: char| !c.is_ascii_digit()).next();
    !number.contains(format.decimal) && last.is_some_and(|l| l.len() <= 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to(from: &str, to: &str, text: &str) -> Option<String> {
        let format = |tag| NumberFormat::of(tag).unwrap();
        convert(text, format(from), format(to))
    }

    #[track_caller]
    fn check(from: &str, target: &str, text: &str, expected: &str) {
        assert_eq!(to(from, target, text).as_deref(), Some(expected));
    }

    #[test]
    fn numbers_change_their_signs() {
        check("en-US", "de-DE", "14.1", "14,1");
        check("en-US", "de-DE", "6,672,508,894.66", "6.672.508.894,66");
        check("en-US", "de-DE", "(1,234) – 5.0%", "(1.234) – 5,0%");
        check("en-US", "de-DE", "€ .05", "€ ,05");
        check("en-US", "de-CH", "1,234.5", "1’234.5");
        check("en-US", "fr-FR", "1,234.5", "1\u{a0}234,5");
        check("en-US", "ja-JP", "1,234.5", "1,234.5");
        check("de-DE", "en-US", "1.234,5 %", "1,234.5 %");
        check("fr-FR", "en-US", "1 234\u{202f}567,5", "1,234,567.5");
        check("de-CH", "en-US", "1'234.50", "1,234.50");
    }

    #[test]
    fn what_is_no_number_stays() {
        check("en-US", "de-DE", "1972-2012", "1972-2012");
        check("en-US", "de-DE", "3.12.2019", "3.12.2019");
        check("en-US", "de-DE", "1,2,3", "1,2,3");
        check("en-US", "de-DE", "0,123", "0,123");
        check("en-US", "de-DE", "12.", "12.");
        check("de-DE", "en-US", "24.12.", "24.12.");
        check("fr-FR", "en-US", "2010 2011 200", "2010 2011 200");
        check("fr-FR", "en-US", "1,234 500", "1.234 500");
    }

    #[test]
    fn the_model_gets_the_rest() {
        assert_eq!(to("en-US", "de-DE", "5.5 km"), None);
        assert_eq!(to("en-US", "de-DE", "١٢٫٥"), None);
        for tag in ["ar-SA", "hi-IN", "en-IN", "tlh"] {
            assert_eq!(NumberFormat::of(tag), None);
        }
    }
}
