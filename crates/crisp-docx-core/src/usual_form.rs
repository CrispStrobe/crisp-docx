//! Bring a package into the form that the other modules expect.
//!
//! They look for the main text in `word/document.xml` and for elements such as
//! `<w:p>`. Both are only customs: some versions of Word write
//! `word/document2.xml`, and tools that rewrite the XML may call the prefix `ns0`.

use std::borrow::Cow;

use crate::ns::{PART_DOCUMENT, PART_DOCUMENT_RELS};
use crate::package::Package;
use crate::xml_tree::{unescape, Document, Elem, Node};

const RELS: &str = "_rels/.rels";
const CONTENT_TYPES: &str = "[Content_Types].xml";
/// The namespace of `w:` as most programs write it, and as "Strict Open XML".
const W_NAMESPACES: [&str; 2] = [
    "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
    "http://purl.oclc.org/ooxml/wordprocessingml/main",
];

/// Give the main text its usual name and the elements of Word their usual prefix.
/// What is not understood stays as it is; reading it reports the error.
pub(crate) fn use_usual_form(pkg: &mut Package) {
    use_usual_name(pkg);
    let unusual: Vec<String> = pkg
        .parts()
        .filter(|(name, bytes)| name.starts_with("word/") && has_other_prefix(name, bytes))
        .map(|(name, _)| name.to_string())
        .collect();
    for part in unusual {
        let doc = pkg.get_part(&part).map(|b| Document::parse(b, &part));
        if let Some(Ok(mut doc)) = doc {
            if use_usual_prefix(&mut doc) {
                pkg.set_part(&part, doc.to_bytes());
            }
        }
    }
}

fn use_usual_name(pkg: &mut Package) {
    if pkg.get_part(PART_DOCUMENT).is_some() {
        return;
    }
    let parse = |part: &str| Document::parse(pkg.get_part(part)?, part).ok();
    let (Some(mut rels), Some(mut types)) = (parse(RELS), parse(CONTENT_TYPES)) else {
        return;
    };
    let is_main = |e: &Elem| {
        let kind = unescape(e.attr(b"Type").unwrap_or_default());
        kind.rsplit('/').next() == Some("officeDocument")
    };
    let Some(main) = elems_mut(&mut rels.root).find(|e| is_main(e)) else {
        return;
    };
    let target = unescape(main.attr(b"Target").unwrap_or_default());
    let old = target.trim_start_matches("./").trim_start_matches('/');
    let (folder, file) = old.rsplit_once('/').unwrap_or(("", old));
    let own_rels = format!("{folder}/_rels/{file}.rels");
    let own_rels = own_rels.trim_start_matches('/');
    let mut own = parse(own_rels);
    if pkg.get_part(old).is_none() || (own.is_none() && pkg.get_part(own_rels).is_some()) {
        return;
    }
    // What the part links to stays where it is.
    for e in own.iter_mut().flat_map(|own| elems_mut(&mut own.root)) {
        let target = unescape(e.attr(b"Target").unwrap_or_default());
        let is_outside = e.attr(b"TargetMode") == Some(b"External");
        if folder != "word" && !is_outside && !target.starts_with(['/', '#']) {
            let target = match folder {
                "" => format!("/{target}"),
                folder => format!("/{folder}/{target}"),
            };
            e.set_attr(b"Target", &target);
        }
    }
    main.set_attr(b"Target", PART_DOCUMENT);
    let name = format!("/{old}");
    for e in elems_mut(&mut types.root) {
        if unescape(e.attr(b"PartName").unwrap_or_default()).eq_ignore_ascii_case(&name) {
            e.set_attr(b"PartName", &format!("/{PART_DOCUMENT}"));
        }
    }
    if let Some(own) = own {
        pkg.rename_part(own_rels, PART_DOCUMENT_RELS);
        pkg.set_part(PART_DOCUMENT_RELS, own.to_bytes());
    }
    pkg.rename_part(old, PART_DOCUMENT);
    pkg.set_part(RELS, rels.to_bytes());
    pkg.set_part(CONTENT_TYPES, types.to_bytes());
}

fn elems_mut(e: &mut Elem) -> impl Iterator<Item = &mut Elem> {
    e.children.iter_mut().filter_map(|n| match n {
        Node::Elem(e) => Some(e),
        _ => None,
    })
}

/// A quick look without parsing, since nearly all documents have the usual prefix.
fn has_other_prefix(name: &str, bytes: &[u8]) -> bool {
    if !name.ends_with(".xml") {
        return false;
    }
    // Namespaces of the root are at the start, but there may be many.
    let start: Cow<str> = String::from_utf8_lossy(&bytes[..bytes.len().min(16 * 1024)]);
    !start.contains("xmlns:w=") && W_NAMESPACES.iter().any(|ns| start.contains(ns))
}

fn use_usual_prefix(doc: &mut Document) -> bool {
    let is_w = |value: &[u8]| W_NAMESPACES.iter().any(|ns| ns.as_bytes() == value);
    let is_declaration = |name: &[u8]| name == b"xmlns" || name.starts_with(b"xmlns:");
    let declared = doc.root.attrs.iter().position(|(_, value)| is_w(value));
    let Some(at) = declared.filter(|&at| is_declaration(&doc.root.attrs[at].0)) else {
        return false;
    };
    let old = doc.root.attrs[at].0.clone();
    if declares_again(&doc.root, &old, false) {
        return false;
    }
    let prefix = old.strip_prefix(b"xmlns:").unwrap_or_default().to_vec();
    doc.root.attrs[at].0 = b"xmlns:w".to_vec();
    rename(&mut doc.root, &prefix);
    true
}

/// Whether something below the root gives `declaration` or `xmlns:w` a new meaning.
fn declares_again(e: &Elem, declaration: &[u8], is_below: bool) -> bool {
    let is_same = |name: &[u8]| name == declaration || name == b"xmlns:w";
    (is_below && e.attrs.iter().any(|(name, _)| is_same(name)))
        || e.elems().any(|c| declares_again(c, declaration, true))
}

fn rename(e: &mut Elem, prefix: &[u8]) {
    if e.prefix() == prefix {
        e.name = [b"w:", e.local()].concat();
    }
    // Attributes without a prefix have no namespace, whatever the default is.
    if !prefix.is_empty() {
        for (name, _) in &mut e.attrs {
            let local = name
                .strip_prefix(prefix)
                .and_then(|rest| rest.strip_prefix(b":"));
            if let Some(local) = local {
                *name = [b"w:", local].concat();
            }
        }
    }
    for child in elems_mut(e) {
        rename(child, prefix);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(parts: &[(&str, &str)]) -> Package {
        let mut pkg = Package::new();
        for (name, xml) in parts {
            pkg.set_part(*name, xml.as_bytes().to_vec());
        }
        use_usual_form(&mut pkg);
        pkg
    }

    fn part(pkg: &Package, name: &str) -> String {
        String::from_utf8(pkg.get_part(name).unwrap().to_vec()).unwrap()
    }

    #[test]
    fn the_main_text_gets_its_usual_name() {
        for target in ["word/document2.xml", "/word/document2.xml"] {
            let rels = format!(
                r#"<Relationships><Relationship Id="rId1" Type="http://x/officeDocument" Target="{target}"/></Relationships>"#
            );
            let pkg = parts(&[
                (RELS, &rels),
                (
                    CONTENT_TYPES,
                    r#"<Types><Override PartName="/word/document2.xml" ContentType="main"/></Types>"#,
                ),
                ("word/document2.xml", "<w:document/>"),
                ("word/_rels/document2.xml.rels", "<Relationships/>"),
            ]);
            assert_eq!(part(&pkg, PART_DOCUMENT), "<w:document/>");
            assert!(pkg.get_part("word/_rels/document.xml.rels").is_some());
            assert!(pkg.get_part("word/document2.xml").is_none());
            assert!(part(&pkg, RELS).contains(r#"Target="word/document.xml""#));
            assert!(part(&pkg, CONTENT_TYPES).contains(r#"PartName="/word/document.xml""#));
        }
    }

    #[test]
    fn a_main_text_in_another_folder() {
        for (folder, prefix) in [("custom/", "/custom/"), ("", "/")] {
            let rels = format!(
                r#"<Relationships><Relationship Type="http://x/officeDocument" Target="{folder}main.xml"/></Relationships>"#
            );
            let own = r#"<Relationships><Relationship Type="http://x/footnotes" Target="notes.xml"/><Relationship Type="http://x/header" Target="/a.xml"/><Relationship Type="http://x/hyperlink" Target="b" TargetMode="External"/></Relationships>"#;
            let pkg = parts(&[
                (RELS, &rels),
                (CONTENT_TYPES, "<Types/>"),
                (&format!("{folder}main.xml"), "<w:document/>"),
                (&format!("{folder}_rels/main.xml.rels"), own),
                (&format!("{folder}notes.xml"), "<w:footnotes/>"),
            ]);
            assert_eq!(part(&pkg, PART_DOCUMENT), "<w:document/>");
            let new = own.replace("notes.xml", &format!("{prefix}notes.xml"));
            assert_eq!(part(&pkg, PART_DOCUMENT_RELS), new);
            let notes = format!("{folder}notes.xml");
            assert_eq!(crate::Story::parts(&pkg).unwrap(), [PART_DOCUMENT, &notes]);
        }
    }

    #[test]
    fn what_is_not_understood_stays() {
        let rels = r#"<Relationships><Relationship Type="http://x/officeDocument" Target="custom/main.xml"/></Relationships>"#;
        let pkg = parts(&[(RELS, rels), (CONTENT_TYPES, "<Types/>")]);
        assert_eq!(part(&pkg, RELS), rels);
    }

    #[test]
    fn the_usual_prefix() {
        let ns = W_NAMESPACES[0];
        let check = |xml: String, expected: String| {
            assert_eq!(
                part(&parts(&[(PART_DOCUMENT, &xml)]), PART_DOCUMENT),
                expected
            );
        };
        check(
            format!(
                r#"<ns0:document xmlns:ns0="{ns}" xmlns:n="r"><ns0:p ns0:a="1" n:id="2" b="3"/><n:x/></ns0:document>"#
            ),
            format!(
                r#"<w:document xmlns:w="{ns}" xmlns:n="r"><w:p w:a="1" n:id="2" b="3"/><n:x/></w:document>"#
            ),
        );
        check(
            format!(r#"<document xmlns="{ns}"><p b="3"/></document>"#),
            format!(r#"<w:document xmlns:w="{ns}"><w:p b="3"/></w:document>"#),
        );
        for same in [
            format!(r#"<w:document xmlns:w="{ns}" xmlns:ns0="{ns}"><ns0:p/></w:document>"#),
            format!(r#"<a:document xmlns:a="{ns}"><b xmlns:a="other"/></a:document>"#),
            format!("<broken xmlns:a=\"{ns}\">"),
        ] {
            check(same.clone(), same);
        }
    }
}
