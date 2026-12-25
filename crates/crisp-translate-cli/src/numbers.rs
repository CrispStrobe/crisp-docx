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

/// A number in running text, in any format.
struct Number<'a> {
    text: &'a str,
    /// Its digits from the first that is not 0, whole and between the signs.
    digits: String,
    parts: Vec<String>,
    /// Whether it belongs to a name, as in "E6000".
    in_name: bool,
    /// The text behind it.
    after: &'a str,
}

/// Words for powers of ten that are no thousands, millions and so on.
const FACTORS: [&str; 15] = [
    "百",
    "千",
    "万",
    "萬",
    "億",
    "亿",
    "兆",
    "천",
    "만",
    "억",
    "조",
    "लाख",
    "करोड़",
    "lakh",
    "crore",
];

impl Number<'_> {
    /// Whether a word for a power of ten follows, as in "100万" or "600 多万".
    fn has_factor(&self) -> bool {
        let word = self
            .after
            .trim_start()
            .trim_start_matches(['多', '余', '餘']);
        FACTORS.iter().any(|factor| word.starts_with(factor))
    }

    /// Whether this is a year or decade without its century, "87" for `year` 1987.
    fn is_short_for(&self, year: &str) -> bool {
        year.len() == 4 && (year.starts_with('1') || year.starts_with("20")) && {
            let (_, short) = year.split_at(2);
            self.text.len() == 2 && self.digits == short.trim_start_matches('0')
        }
    }

    /// Whether this is `digits` with a word for the zeros, as "25 Tausend" is 25,000
    /// and "4.5万" is 45,000. "5 Euro" is not 500.
    fn is_scaled(&self, digits: &str) -> bool {
        let zeros = |s: &str| s.len() - s.trim_end_matches('0').len();
        if self.digits.trim_end_matches('0') != digits.trim_end_matches('0') {
            return false;
        }
        if self.has_factor() {
            return true;
        }
        let decimals = match &self.parts[..] {
            [_, decimals] if decimals.len() != 3 => decimals.len(),
            _ => 0,
        };
        let power = (zeros(digits) + decimals).saturating_sub(zeros(&self.digits));
        self.after.trim_start().starts_with(char::is_alphabetic) && power >= 3 && power % 3 == 0
    }
}

/// The numbers that a translation lost and those that it has instead or in addition.
/// Numbers of two digits count only if there are both, as if 12 became 21: alone,
/// they may just have become words.
pub fn changed<'a>(source: &'a str, translation: &'a str) -> (Vec<&'a str>, Vec<&'a str>) {
    let mut lost = missing(source, translation);
    let mut new = missing(translation, source);
    let small = (
        missing_small(source, translation),
        missing_small(translation, source),
    );
    if !small.0.is_empty() && !small.1.is_empty() {
        lost.extend(small.0);
        new.extend(small.1);
    }
    (lost, new)
}

fn missing_small<'a>(text: &'a str, other: &str) -> Vec<&'a str> {
    let others = numbers(other);
    let has = |digits: &str| {
        // Also as the end of a year.
        let is_end = |n: &Number| n.digits.ends_with(digits);
        others
            .iter()
            .any(|n| is_end(n) || n.parts.iter().any(|part| part == digits))
    };
    let mut out: Vec<&str> = Vec::new();
    for n in numbers(text) {
        let is_small = n.text.chars().count() == 2 && n.digits.len() == 2 && !n.in_name;
        if is_small && !has(&n.digits) && !out.contains(&n.text) {
            out.push(n.text);
        }
    }
    out
}

/// The numbers of `text` with three or more digits that `other`, its translation or
/// source, does not have. Smaller ones often become words, "12" to "zwölf". Other
/// ways to write a number count as the same: "1,234.5" and "1.234,5", "25,000" and
/// "25 Tausend", "2024" and "٢٠٢٤".
fn missing<'a>(text: &'a str, other: &str) -> Vec<&'a str> {
    let others = numbers(other);
    let has = |digits: &String| {
        others
            .iter()
            .any(|n| n.digits == *digits || n.parts.contains(digits))
    };
    let has_scaled = |n: &Number| {
        // "100万" is "1 million".
        let word = |o: &Number| o.after.trim_start().starts_with(char::is_alphabetic);
        let same = |o: &Number| o.digits.trim_end_matches('0') == n.digits.trim_end_matches('0');
        others
            .iter()
            .any(|o| o.is_scaled(&n.digits) || (n.has_factor() && word(o) && same(o)))
    };
    // "0500" is "05:00" or "5h00".
    let has_time = |n: &Number| {
        n.text.len() == 4
            && n.parts.len() == 1
            && n.text.is_ascii()
            && others.windows(2).any(|pair| {
                let (hours, minutes) = n.text.split_at(2);
                pair[1].text == minutes
                    && pair[0].digits == hours.trim_start_matches('0')
                    && matches!(pair[0].after.chars().next(), Some(':' | '：' | 'h' | 'H'))
            })
    };
    let mut out: Vec<&str> = Vec::new();
    for n in numbers(text) {
        let is_there = has(&n.digits)
            || n.parts.iter().all(has)
            || has_scaled(&n)
            || has_time(&n)
            || others.iter().any(|o| o.is_short_for(n.text));
        if n.digits.len() >= 3 && !n.in_name && !is_there && !out.contains(&n.text) {
            out.push(n.text);
        }
    }
    out
}

fn numbers(text: &str) -> Vec<Number<'_>> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let digit = |i: usize| chars.get(i).and_then(|&(_, c)| digit(c));
    let run = |from: usize| (from..).take_while(|&i| digit(i).is_some()).count();
    let is_letter = |i: usize| chars.get(i).is_some_and(|&(_, c)| c.is_alphabetic());
    let significant = |s: &str| s.trim_start_matches('0').to_string();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        let mut parts: Vec<String> = Vec::new();
        loop {
            let len = run(i);
            if len == 0 {
                break;
            }
            parts.push((i..i + len).filter_map(digit).collect());
            i += len;
            let next = run(i + 1);
            let joins = match chars.get(i) {
                Some((_, '.' | ',' | '٫' | '٬')) => next > 0,
                Some((_, '\'' | '’' | ' ' | SPACE | '\u{202f}' | '\u{2009}')) => next == 3,
                _ => false,
            };
            if !joins {
                break;
            }
            i += 1;
        }
        if parts.is_empty() {
            i += 1;
            continue;
        }
        let end = chars.get(i).map_or(text.len(), |&(at, _)| at);
        out.push(Number {
            text: &text[chars[start].0..end],
            digits: significant(&parts.concat()),
            parts: parts.iter().map(|part| significant(part)).collect(),
            in_name: start > 0 && is_letter(start - 1),
            after: &text[end..],
        });
    }
    out
}

/// The digit from 0 to 9 that `c` is in one of the scripts with digits of their own.
pub fn digit(c: char) -> Option<char> {
    // Latin, Arabic, Persian, Devanagari, Bengali, Thai, full width.
    const ZEROS: [char; 7] = ['0', '٠', '۰', '०', '০', '๐', '０'];
    let value = |zero: char| (c as u32).checked_sub(zero as u32).filter(|v| *v < 10);
    ZEROS
        .into_iter()
        .find_map(value)
        .and_then(|v| char::from_digit(v, 10))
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
    fn numbers_of_two_digits_must_change_to_another() {
        let none = (vec![], vec![]);
        for (source, translation, expected) in [
            ("all 12 bills", "alle 21 Gesetze", (vec!["12"], vec!["21"])),
            ("all 12 bills", "alle zwölf Gesetze", none.clone()),
            ("all twelve bills", "alle 12 Gesetze", none.clone()),
            ("from 1981-87", "von 1981 bis 1987", none.clone()),
            (
                "on May 12, in 5 days",
                "am 12.05., in 5 Tagen",
                none.clone(),
            ),
            ("1 of 2", "3 von 4", none.clone()),
            ("500 of 12", "50 von 12", (vec!["500"], vec![])),
            (
                "500 of 12",
                "5.000 von 13",
                (vec!["500", "12"], vec!["5.000", "13"]),
            ),
        ] {
            assert_eq!(changed(source, translation), expected, "{source}");
        }
    }

    #[test]
    fn changed_numbers_are_found() {
        for (text, other, expected) in [
            ("“500 actually.”", "„Eigentlich 50.“", vec!["500"]),
            ("a rise of 17.9 %", "ein Anstieg um 19,7 %", vec!["17.9"]),
            ("€100m ($110m)", "100 Millionen Euro", vec!["110"]),
            ("1,500 people", "500 Menschen", vec!["1,500"]),
            ("500 euros", "5.000 Euro", vec!["500"]),
            ("5.000 Euro", "500 euros", vec!["5.000"]),
            ("500 euros", "5 Euro", vec!["500"]),
            ("in 1998 and 1998", "1989", vec!["1998"]),
            ("in 1998", "im Jahr", vec!["1998"]),
            ("in 1998", "im Jahr 1987 mit 89", vec!["1998"]),
            ("at 0530", "um 5:00 Uhr", vec!["0530"]),
            ("100 people", "1 Person", vec!["100"]),
            ("im Jahr ٢٠٢٤", "in 2023", vec!["٢٠٢٤"]),
        ] {
            assert_eq!(missing(text, other), expected, "{text}");
        }
        for (text, other) in [
            ("1,234.5 km in 2010.", "2010: 1.234,5 km"),
            ("6,672,508 euros", "6\u{a0}672\u{a0}508 euros"),
            ("around $25,000", "rund 25 Tausend Dollar"),
            ("1,350,000 tonnes", "1,35 Millionen Tonnen"),
            ("4.500.000 €", "€4.5 million"),
            ("250,000 people", "2.5 लाख लोग"),
            ("more than 45,000", "超过4.5万"),
            ("$16 billion or 160", "160億ドル"),
            ("超过 100 万吨", "over 1 million tonnes"),
            ("600 多万英镑", "a £6 million-plus plan"),
            ("de 1981 à 1987", "from 1981-87"),
            ("in the 1970s", "in den 70ern"),
            ("At 0500 sharp", "Um 05:00 Uhr"),
            ("At 0430", "À 4h30"),
            ("in 2024", "في عام ٢٠٢٤"),
            ("on 12.03.2020", "le 12/3/2020"),
            ("all 12 bills", "alle zwölf Gesetze"),
            ("with E6000", "mit Klebstoff"),
            ("pages 007 and 000", "Seiten 7 und 0"),
        ] {
            assert_eq!(missing(text, other), Vec::<&str>::new(), "{text}");
        }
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
