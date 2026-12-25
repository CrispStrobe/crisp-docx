//! Descriptions of images, shapes and tables ("alternative text").

use crate::xml_tree::{escape, unescape, Elem, Node};

/// The descriptions in and below `root`, each once. Names of files, which Word enters
/// by itself for some images, are not among them.
pub(crate) fn all(root: &Elem) -> Vec<String> {
    fn collect(e: &Elem, out: &mut Vec<String>) {
        for name in attributes(e) {
            let text = unescape(e.attr(name).unwrap_or_default());
            if !text.trim().is_empty() && !is_file(&text) && !out.contains(&text) {
                out.push(text);
            }
        }
        e.elems().for_each(|child| collect(child, out));
    }
    let mut out = Vec::new();
    collect(root, &mut out);
    out
}

/// Give the descriptions with a text in `new` the one that belongs to it.
pub(crate) fn replace(e: &mut Elem, new: &[(String, &str)]) {
    for name in attributes(e) {
        let text = unescape(e.attr(name).unwrap_or_default());
        if let Some((_, new)) = new.iter().find(|(old, _)| *old == text) {
            // A line break as it is would be read as a space.
            let value = escape(new).replace('\n', "&#xA;");
            if let Some(slot) = e.attrs.iter_mut().find(|(n, _)| n == name) {
                slot.1 = value.into_bytes();
            }
        }
    }
    for child in &mut e.children {
        if let Node::Elem(child) = child {
            replace(child, new);
        }
    }
}

fn attributes(e: &Elem) -> &'static [&'static [u8]] {
    match (e.prefix(), e.local()) {
        (_, b"docPr" | b"cNvPr") => &[b"descr", b"title"],
        (b"v", _) => &[b"alt"],
        (b"w", b"tblCaption" | b"tblDescription") => &[b"w:val"],
        _ => &[],
    }
}

fn is_file(text: &str) -> bool {
    let is_name = |text: &str| {
        text.rsplit_once('.').is_some_and(|(name, ending)| {
            let is_ending = |c: char| c.is_ascii_alphanumeric();
            !name.is_empty() && (2..=4).contains(&ending.len()) && ending.chars().all(is_ending)
        })
    };
    let text = text.trim();
    let is_path = text.contains(":\\") || text.contains("://") || text.starts_with('/');
    is_name(text) && (is_path || !text.contains(char::is_whitespace))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml_tree::Document;

    const XML: &str = r#"<w:p><wp:docPr id="1" name="Picture 1" descr="A &quot;dog&quot;&#xA;outside" title="Dog"/><pic:cNvPr descr="A &quot;dog&quot;&#xA;outside"/><v:shape alt="Dog" id="Dog"/><w:tblCaption w:val="Costs"/><wp:docPr descr="santa.wmf"/><wp:docPr descr=" "/></w:p>"#;

    #[test]
    fn descriptions_are_found_and_replaced() {
        let mut doc = Document::parse(XML.as_bytes(), "x").unwrap();
        let old = all(&doc.root);
        assert_eq!(old, ["A \"dog\"\noutside", "Dog", "Costs"]);
        let new = [
            (old[0].clone(), "Ein <Hund>\ndraußen"),
            (old[1].clone(), "Hund"),
        ];
        replace(&mut doc.root, &new);
        let xml = String::from_utf8(doc.to_bytes()).unwrap();
        assert_eq!(
            xml.matches("descr=\"Ein &lt;Hund&gt;&#xA;draußen\"")
                .count(),
            2
        );
        assert!(xml.contains(r#"title="Hund""#) && xml.contains(r#"alt="Hund" id="Dog""#));
        assert!(xml.contains(r#"w:val="Costs""#) && xml.contains("santa.wmf"));
    }

    #[test]
    fn names_of_files() {
        for name in [
            "a.png",
            "C:\\My files\\a.jpeg",
            "http://x.org/a b.gif",
            "/tmp/a b.png",
        ] {
            assert!(is_file(name), "{name}");
        }
        for text in [
            "A dog.",
            "Dog",
            "See fig.1",
            "Version 2.10",
            "Costs in the U.S.A",
        ] {
            assert!(!is_file(text), "{text}");
        }
    }
}
