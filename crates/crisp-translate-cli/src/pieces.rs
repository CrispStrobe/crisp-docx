//! What of a paragraph goes to the model: the parts between tabs, each alone.
//!
//! Models turn tabs into spaces, which breaks the lines of a table of contents.
//! Divided, "1.1 → Housing → 12" also asks for the same text as the heading.

/// The texts to translate in a paragraph; none if it has no words.
pub fn pieces(paragraph: &str) -> Vec<&str> {
    paragraph
        .split('\t')
        .map(str::trim)
        .filter(|piece| needs_translation(paragraph, piece))
        .collect()
}

fn needs_translation(paragraph: &str, piece: &str) -> bool {
    // Numbers alone can need another format, but not the page numbers and the
    // numbers of headings that stand between tabs.
    let numbers = !paragraph.contains('\t');
    // A model that gets nothing but a web address says that it cannot open it.
    let is_address = |word: &&str| word.contains("://") || word.starts_with("www.");
    let mut words = piece.split_whitespace().filter(|w| !is_address(w));
    words.any(|w| w.contains(|c: char| c.is_alphabetic() || numbers && c.is_alphanumeric()))
}

/// The paragraph with each piece replaced; the first piece that `translation`
/// does not know if there is one.
pub fn replace<'a, 'p>(
    paragraph: &'p str,
    translation: impl Fn(&str) -> Option<&'a str>,
) -> Result<String, &'p str> {
    let mut out = String::new();
    for (i, part) in paragraph.split('\t').enumerate() {
        if i > 0 {
            out.push('\t');
        }
        let piece = part.trim();
        if !needs_translation(paragraph, piece) {
            out.push_str(part);
            continue;
        }
        let (before, after) = part.split_once(piece).unwrap_or(("", ""));
        out.push_str(before);
        out.push_str(translation(piece).ok_or(piece)?.trim());
        out.push_str(after);
    }
    Ok(out)
}

/// The pieces of a paragraph with their part of its `translation`, unless this has
/// another number of tabs.
pub fn pairs<'a>(paragraph: &'a str, translation: &'a str) -> Vec<(&'a str, &'a str)> {
    let parts = paragraph.split('\t').map(str::trim);
    let translated: Vec<&str> = translation.split('\t').map(str::trim).collect();
    if parts.clone().count() != translated.len() {
        return Vec::new();
    }
    let pairs = parts.zip(translated);
    pairs
        .filter(|(piece, to)| needs_translation(paragraph, piece) && !to.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_between_tabs_is_translated_alone() {
        let line = "1.1\tHousing\t12";
        assert_eq!(pieces(line), ["Housing"]);
        let known = |text: &str| (text == "Housing").then_some(" Wohnen ");
        assert_eq!(replace(line, known), Ok("1.1\tWohnen\t12".into()));
        assert_eq!(replace("\tHousing \t", known), Ok("\tWohnen \t".into()));
        assert_eq!(replace("Table 1\tHousing", known), Err("Table 1"));
        assert_eq!(pairs(line, "1.1\tWohnen\t12"), [("Housing", "Wohnen")]);
        assert_eq!(pairs(line, "1.1 Wohnen\t12"), []);
    }

    #[test]
    fn numbers_and_empty_paragraphs() {
        assert_eq!(pieces("17.9 "), ["17.9"]);
        assert_eq!(pieces("\t17.9"), Vec::<&str>::new());
        assert_eq!(pieces(" http://www.example.org/a "), Vec::<&str>::new());
        assert_eq!(pieces("See www.example.org"), ["See www.example.org"]);
        assert_eq!(pieces(" – \t"), Vec::<&str>::new());
        assert_eq!(replace("\t17.9", |_| None), Ok("\t17.9".into()));
    }
}
