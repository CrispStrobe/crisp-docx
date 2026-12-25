//! Give converted notes the styles of their new kind, as Word does.

use std::collections::HashMap;

use crate::notes_kind::NotesKind;
use crate::notes_merge::{names, walk};
use crate::ns::PART_DOCUMENT;
use crate::package::Package;
use crate::story::related_parts;
use crate::xml_tree::{unescape, Document, Elem};

/// Style ids of the other kind of note with those of the target.
type StyleIds = HashMap<String, String>;

/// Exchange the styles of the notes and their marks for those of `target`. Styles that
/// the document does not define for this kind stay as they are. A part that cannot be
/// read does as well: the notes themselves are converted by now.
pub(crate) fn use_note_styles(pkg: &mut Package, target: NotesKind) {
    let ids = note_styles(pkg, target);
    if ids.is_empty() {
        return;
    }
    let (_, to) = names(target);
    let reference = format!("{to}Reference");
    for (part, is_text) in [
        (PART_DOCUMENT.to_owned(), true),
        (format!("word/{to}s.xml"), false),
    ] {
        let Some(mut doc) = parse(pkg, &part) else {
            continue;
        };
        let mut is_changed = false;
        walk(&mut doc.root, &mut |e| {
            // Only the marks of the notes in the text, all in the notes.
            let is_mark = || e.elems().any(|e| e.local() == reference.as_bytes());
            if !is_text || (e.local() == b"r" && is_mark()) {
                is_changed |= exchange(e, &ids);
            }
        });
        if is_changed {
            pkg.set_part(&part, doc.to_bytes());
        }
    }
}

fn parse(pkg: &Package, part: &str) -> Option<Document> {
    Document::parse(pkg.get_part(part)?, part).ok()
}

/// Exchange the style in the properties of a paragraph or run.
fn exchange(e: &mut Elem, ids: &StyleIds) -> bool {
    let (props, style) = match e.local() {
        b"p" => ("pPr", "pStyle"),
        b"r" => ("rPr", "rStyle"),
        _ => return false,
    };
    let prefix = match e.prefix() {
        b"" => String::new(),
        prefix => format!("{}:", String::from_utf8_lossy(prefix)),
    };
    let name = |local: &str| format!("{prefix}{local}").into_bytes();
    let style = e
        .child_mut(&name(props))
        .and_then(|props| props.child_mut(&name(style)));
    let Some(style) = style else { return false };
    let id = style.attrs.iter().find(|(name, _)| is_value(name));
    let Some((name, id)) = id else { return false };
    let Some(new) = ids.get(&unescape(id)) else {
        return false;
    };
    let name = name.clone();
    style.set_attr(&name, new);
    true
}

fn is_value(name: &[u8]) -> bool {
    name == b"val" || name.ends_with(b":val")
}

/// The styles by their names, which are the same in all languages, and the character
/// styles that are linked to them.
fn note_styles(pkg: &Package, target: NotesKind) -> StyleIds {
    let (from, to) = names(target);
    let mut out = StyleIds::new();
    let parts = related_parts(pkg, PART_DOCUMENT, &["styles"]).unwrap_or_default();
    for doc in parts.iter().filter_map(|part| parse(pkg, part)) {
        let value = |style: &Elem, name: &[u8]| {
            let child = style.elems().find(|e| e.local() == name)?;
            let value = child.attrs.iter().find(|(name, _)| is_value(name))?;
            Some(unescape(&value.1))
        };
        let id = |style: &Elem| {
            let is_id = |name: &[u8]| name == b"styleId" || name.ends_with(b":styleId");
            let id = style.attrs.iter().find(|(name, _)| is_id(name))?;
            Some(unescape(&id.1))
        };
        let find = |name: String| {
            doc.root.elems().find(|style| {
                style.local() == b"style"
                    && value(style, b"name").is_some_and(|own| own.eq_ignore_ascii_case(&name))
            })
        };
        // LibreOffice calls the mark at the note itself "Footnote Characters".
        for kind in ["text", "reference", "characters"] {
            let styles = (find(format!("{from} {kind}")), find(format!("{to} {kind}")));
            let (Some(old), Some(new)) = styles else {
                continue;
            };
            out.extend(id(old).zip(id(new)));
            out.extend(value(old, b"link").zip(value(new, b"link")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes_merge::merge_notes_kind;
    use crate::ns::{CT_ENDNOTES, CT_FOOTNOTES, PART_CONTENT_TYPES, PART_DOCUMENT_RELS};

    const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

    fn note(kind: &str, id: u32, style: &str) -> String {
        format!(
            r#"<w:{kind} w:id="{id}"><w:p><w:pPr><w:pStyle w:val="{style}T"/></w:pPr><w:r><w:rPr><w:rStyle w:val="{style}R"/></w:rPr><w:{kind}Ref/></w:r><w:r><w:rPr><w:rStyle w:val="Fett"/></w:rPr><w:t>x</w:t></w:r></w:p></w:{kind}>"#
        )
    }

    fn mark(kind: &str, id: u32, style: &str) -> String {
        format!(
            r#"<w:r><w:rPr><w:rStyle w:val="{style}R"/></w:rPr><w:{kind}Reference w:id="{id}"/></w:r>"#
        )
    }

    /// A document with a footnote and perhaps an endnote, and with these styles.
    fn package(styles: &[(&str, &str)], has_endnote: bool) -> Package {
        let mut pkg = Package::new();
        let mut put = |part: &str, xml: String| pkg.set_part(part, xml.into_bytes());
        let mut text = mark("footnote", 1, "F");
        // A word that somebody made look like a mark.
        text += r#"<w:r><w:rPr><w:rStyle w:val="FR"/></w:rPr><w:t>2</w:t></w:r>"#;
        let mut kinds = vec!["footnote"];
        if has_endnote {
            text += &mark("endnote", 1, "E");
            kinds.push("endnote");
        }
        put(
            PART_DOCUMENT,
            format!(r#"<w:document xmlns:w="{W}"><w:body><w:p>{text}</w:p></w:body></w:document>"#),
        );
        let mut rels =
            format!(r#"<Relationship Id="rId9" Type="{R}/styles" Target="styles.xml"/>"#);
        let mut types = String::new();
        for kind in kinds {
            let style = if kind == "footnote" { "F" } else { "E" };
            let own = note(kind, 1, style);
            put(
                &format!("word/{kind}s.xml"),
                format!(r#"<w:{kind}s xmlns:w="{W}">{own}</w:{kind}s>"#),
            );
            rels +=
                &format!(r#"<Relationship Id="{kind}" Type="{R}/{kind}s" Target="{kind}s.xml"/>"#);
            let content = if kind == "footnote" {
                CT_FOOTNOTES
            } else {
                CT_ENDNOTES
            };
            types +=
                &format!(r#"<Override PartName="/word/{kind}s.xml" ContentType="{content}"/>"#);
        }
        let ns = "http://schemas.openxmlformats.org/package/2006";
        put(
            PART_DOCUMENT_RELS,
            format!(r#"<Relationships xmlns="{ns}/relationships">{rels}</Relationships>"#),
        );
        put(
            PART_CONTENT_TYPES,
            format!(r#"<Types xmlns="{ns}/content-types">{types}</Types>"#),
        );
        let styles = styles.iter().map(|(id, name)| {
            format!(r#"<w:style w:styleId="{id}"><w:name w:val="{name}"/></w:style>"#)
        });
        let styles: String = styles.collect();
        put(
            "word/styles.xml",
            format!(r#"<w:styles xmlns:w="{W}">{styles}</w:styles>"#),
        );
        pkg
    }

    fn converted(mut pkg: Package) -> (String, String) {
        merge_notes_kind(&mut pkg, NotesKind::Endnotes).unwrap();
        let text = |part| String::from_utf8(pkg.get_part(part).unwrap().to_vec()).unwrap();
        (text(PART_DOCUMENT), text("word/endnotes.xml"))
    }

    const ALL: [(&str, &str); 4] = [
        ("FT", "footnote text"),
        ("FR", "footnote reference"),
        ("ET", "endnote text"),
        ("ER", "Endnote Reference"),
    ];

    #[test]
    fn notes_get_the_styles_of_their_new_kind() {
        for has_endnote in [false, true] {
            let (text, notes) = converted(package(&ALL, has_endnote));
            assert!(
                !notes.contains(r#""FT""#) && !notes.contains(r#""FR""#),
                "{notes}"
            );
            let count = 1 + usize::from(has_endnote);
            assert_eq!(notes.matches(r#"w:pStyle w:val="ET""#).count(), count);
            assert_eq!(notes.matches(r#"w:rStyle w:val="Fett""#).count(), count);
            assert_eq!(text.matches(r#"w:rStyle w:val="ER""#).count(), count);
            assert!(text.contains(r#"<w:rStyle w:val="FR"/></w:rPr><w:t>2</w:t>"#));
        }
    }

    #[test]
    fn missing_styles_and_broken_parts() {
        let (text, notes) = converted(package(&ALL[..3], false));
        assert!(notes.contains(r#""ET""#) && notes.contains(r#""FR""#));
        assert!(!text.contains(r#""ER""#));
        let mut pkg = package(&ALL, false);
        pkg.set_part("word/styles.xml", b"<w:styles".to_vec());
        assert!(converted(pkg).1.contains(r#""FT""#));
    }
}
