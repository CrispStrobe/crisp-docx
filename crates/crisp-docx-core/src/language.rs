//! Change the language the document is marked as, after a translation.
//!
//! Word checks spelling, hyphenates and picks fonts by these marks. They are
//! in the defaults, in styles and on single runs. Marks of other languages,
//! such as on a Latin quotation, stay as they are.

use crate::error::Result;
use crate::ns::{PART_SETTINGS, PART_STYLES};
use crate::package::Package;
use crate::story::Story;
use crate::xml_tree::{unescape, Document, Elem, Node};

/// Mark text that is marked as `from` as `to`, and make `to` the default.
/// Both are language tags such as `en-US`; only the language of `from` counts,
/// not its region. Without `from` it is the language of the document so far.
///
/// The parts in `keep` are not translated: their text is marked as `from`, since
/// the default no longer says so.
pub fn set_language(
    pkg: &mut Package,
    from: Option<&str>,
    to: &str,
    keep: &[String],
) -> Result<()> {
    let slot = slot(to);
    let mut styles = parse(pkg, PART_STYLES)?;

    // Each mark has one language for Latin script, one for East Asian and one
    // for right-to-left and other complex scripts. If the text moves from one
    // to another, the old mark there is what the document had as a default.
    let default = styles.as_ref().and_then(|s| {
        let default = s.root.child(b"w:docDefaults")?.child(b"w:rPrDefault")?;
        let tag = default.child(b"w:rPr")?.child(b"w:lang")?.attr(slot)?;
        Some(unescape(tag))
    });
    let old = from
        .filter(|from| self::slot(from) == slot)
        .map(str::to_string)
        .or(default.clone())
        .unwrap_or_else(|| "en-US".into());
    // The same language, but perhaps with another region.
    let kept = default
        .filter(|tag| language(tag) == language(&old))
        .unwrap_or_else(|| old.clone());
    let mut own_language: Vec<Vec<u8>> = Vec::new();
    let replace = |e: &mut Elem| {
        let is_old = |tag: &[u8]| language(&unescape(tag)) == language(&old);
        if e.name == b"w:lang" && e.attr(slot).is_some_and(is_old) {
            e.set_attr(slot, to);
        }
    };

    if let Some(doc) = &mut styles {
        for style in doc.root.elems() {
            let lang = style.child(b"w:rPr").and_then(|r| r.child(b"w:lang"));
            if lang.is_some_and(|l| l.attr(slot).is_some()) {
                own_language.extend(style.attr(b"w:styleId").map(<[u8]>::to_vec));
            }
        }
        each_elem(&mut doc.root, &replace);
        if doc.root.name == b"w:styles" {
            let defaults = child_before(&mut doc.root, b"w:docDefaults", |_| true);
            let defaults = child_before(defaults, b"w:rPrDefault", |_| true);
            let rpr = child_before(defaults, b"w:rPr", |_| false);
            child_before(rpr, b"w:lang", follows_lang).set_attr(slot, to);
        }
        pkg.set_part(PART_STYLES, doc.to_bytes());
    }
    let mark = |e: &mut Elem| {
        if e.name != b"w:r" || e.child(b"w:t").is_none() {
            return;
        }
        let style = e.child(b"w:rPr").and_then(|r| r.child(b"w:rStyle"));
        let style = style.and_then(|s| s.attr(b"w:val")).unwrap_or_default();
        if own_language.iter().any(|id| id == style) {
            return;
        }
        let rpr = child_before(e, b"w:rPr", |_| true);
        let lang = child_before(rpr, b"w:lang", follows_lang);
        if lang.attr(slot).is_none() {
            lang.set_attr(slot, &kept);
        }
    };
    // A language in another script does not change what the old text counts as.
    let same_script = from.map_or(true, |from| self::slot(from) == slot);
    for part in Story::parts(pkg)? {
        if let Some(mut doc) = parse(pkg, &part)? {
            if !keep.contains(&part) {
                each_elem(&mut doc.root, &replace);
            } else if same_script {
                each_elem(&mut doc.root, &mark);
            }
            pkg.set_part(&part, doc.to_bytes());
        }
    }
    if let Some(mut doc) = parse(pkg, PART_SETTINGS)? {
        // This says that the spelling has been checked already.
        let is_state = |n: &Node| matches!(n, Node::Elem(e) if e.name == b"w:proofState");
        doc.root.children.retain(|n| !is_state(n));
        if let Some(theme) = doc.root.child_mut(b"w:themeFontLang") {
            theme.set_attr(slot, to);
        }
        pkg.set_part(PART_SETTINGS, doc.to_bytes());
    }
    Ok(())
}

fn parse(pkg: &Package, part: &str) -> Result<Option<Document>> {
    let bytes = pkg.get_part(part);
    bytes.map(|b| Document::parse(b, part)).transpose()
}

/// What has to stand after `w:lang` in `w:rPr`.
fn follows_lang(e: &Elem) -> bool {
    // Extensions such as `w14:shadow` come after all others.
    e.prefix() != b"w"
        || matches!(
            e.name.as_slice(),
            b"w:eastAsianLayout" | b"w:specVanish" | b"w:oMath" | b"w:rPrChange"
        )
}

/// `de` for `de-AT`. The two forms of Norwegian count as one.
fn language(tag: &str) -> String {
    let language = tag.split(['-', '_']).next().unwrap_or_default();
    match language.to_ascii_lowercase().as_str() {
        "nb" | "nn" => "no".into(),
        other => other.into(),
    }
}

/// The attribute of `w:lang` for the script of a language.
fn slot(tag: &str) -> &'static [u8] {
    match language(tag).as_str() {
        "zh" | "ja" | "ko" => b"w:eastAsia",
        "ar" | "he" | "fa" | "ur" | "yi" | "ps" | "sd" | "ug" | "dv" | "syr" | "ckb" | "hi"
        | "bn" | "ta" | "te" | "mr" | "gu" | "kn" | "ml" | "pa" | "ne" | "si" | "th" | "lo"
        | "km" | "my" => b"w:bidi",
        _ => b"w:val",
    }
}

fn each_elem(e: &mut Elem, visit: &impl Fn(&mut Elem)) {
    visit(e);
    for node in &mut e.children {
        if let Node::Elem(child) = node {
            each_elem(child, visit);
        }
    }
}

/// The child with this name. If there is none, it is added before the first
/// child that has to follow it.
fn child_before<'a>(e: &'a mut Elem, name: &[u8], follows: impl Fn(&Elem) -> bool) -> &'a mut Elem {
    let at = e.child_index(name).unwrap_or_else(|| {
        let is_after = |n: &Node| matches!(n, Node::Elem(c) if follows(c));
        let at = e.children.iter().position(is_after);
        let at = at.unwrap_or(e.children.len());
        e.children.insert(at, Node::Elem(Elem::new(name)));
        at
    });
    match &mut e.children[at] {
        Node::Elem(child) => child,
        _ => unreachable!("child_index and the insertion give an element"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direction::is_right_to_left;
    use crate::ns::PART_DOCUMENT;

    fn wrap(root: &str, xml: &str) -> Vec<u8> {
        format!(r#"<w:{root} xmlns:w="w">{xml}</w:{root}>"#).into_bytes()
    }

    /// Returns the inside of the main text, the styles and the settings.
    fn run(from: Option<&str>, to: &str, parts: [&str; 3]) -> [String; 3] {
        let names = [
            (PART_DOCUMENT, "document"),
            (PART_STYLES, "styles"),
            (PART_SETTINGS, "settings"),
        ];
        let mut pkg = Package::new();
        for ((part, root), xml) in names.into_iter().zip(parts) {
            pkg.set_part(part, wrap(root, xml));
        }
        set_language(&mut pkg, from, to, &[]).unwrap();
        names.map(|(part, root)| {
            let xml = String::from_utf8(pkg.get_part(part).unwrap().to_vec()).unwrap();
            let start = xml.find('>').unwrap() + 1;
            let end = xml.rfind(&format!("</w:{root}>")).unwrap_or(start);
            xml[start..end].to_string()
        })
    }

    const DEFAULTS: &str = r#"<w:docDefaults><w:rPrDefault><w:rPr><w:lang w:val="en-US" w:eastAsia="ja-JP" w:bidi="ar-SA"/></w:rPr></w:rPrDefault></w:docDefaults>"#;

    #[test]
    fn marks_go_before_extensions() {
        let mut doc = Document::parse(b"<w:rPr><w:b/><w14:shadow/></w:rPr>", "x").unwrap();
        child_before(&mut doc.root, b"w:lang", follows_lang);
        let xml = String::from_utf8(doc.to_bytes()).unwrap();
        assert_eq!(xml, "<w:rPr><w:b/><w:lang/><w14:shadow/></w:rPr>");
    }

    #[test]
    fn marks_of_the_source_language_change_and_others_stay() {
        let [doc, styles, settings] = run(
            Some("en-US"),
            "de-DE",
            [
                r#"<w:lang w:val="en-GB"/><w:lang w:val="la-Latn"/><w:lang w:bidi="ar-SA"/>"#,
                DEFAULTS,
                r#"<w:proofState w:spelling="clean"/><w:themeFontLang w:val="en-US"/>"#,
            ],
        );
        assert_eq!(
            doc,
            r#"<w:lang w:val="de-DE"/><w:lang w:val="la-Latn"/><w:lang w:bidi="ar-SA"/>"#
        );
        assert_eq!(styles, DEFAULTS.replace("en-US", "de-DE"));
        assert_eq!(settings, r#"<w:themeFontLang w:val="de-DE"/>"#);
    }

    #[test]
    fn a_missing_default_is_added_in_its_place() {
        let [_, styles, _] = run(Some("en"), "de-DE", ["", "<w:style/>", ""]);
        assert_eq!(
            styles,
            r#"<w:docDefaults><w:rPrDefault><w:rPr><w:lang w:val="de-DE"/></w:rPr></w:rPrDefault></w:docDefaults><w:style/>"#
        );
        let before = r#"<w:docDefaults><w:rPrDefault><w:rPr><w:b/><w:specVanish/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults>"#;
        let [_, styles, _] = run(Some("en"), "de-DE", ["", before, ""]);
        let after = r#"<w:b/><w:lang w:val="de-DE"/><w:specVanish/>"#;
        assert_eq!(styles, before.replace("<w:b/><w:specVanish/>", after));
    }

    #[test]
    fn from_one_script_to_another() {
        let runs = r#"<w:lang w:val="en-US"/><w:lang w:val="la-Latn"/>"#;
        let [doc, styles, _] = run(Some("ja-JP"), "fr-FR", [runs, DEFAULTS, ""]);
        assert_eq!(doc, runs.replace("en-US", "fr-FR"));
        assert_eq!(styles, DEFAULTS.replace("en-US", "fr-FR"));

        let [doc, styles, _] = run(Some("en-US"), "zh-CN", [runs, DEFAULTS, ""]);
        assert_eq!(doc, runs);
        assert_eq!(styles, DEFAULTS.replace("ja-JP", "zh-CN"));
    }

    #[test]
    fn an_unknown_source_is_the_default_language() {
        let runs = r#"<w:lang w:val="nn-NO"/><w:lang w:val="en-US"/>"#;
        let defaults = DEFAULTS.replace("en-US", "nb-NO");
        let [doc, ..] = run(None, "sv-SE", [runs, &defaults, ""]);
        assert_eq!(doc, runs.replace("nn-NO", "sv-SE"));
    }

    #[test]
    fn only_the_main_text_is_required() {
        let mut pkg = Package::new();
        let text = wrap("document", r#"<w:lang w:val="en-US"/>"#);
        pkg.set_part(PART_DOCUMENT, text);
        set_language(&mut pkg, None, "de-DE", &[]).unwrap();
        let text = wrap("document", r#"<w:lang w:val="de-DE"/>"#);
        assert_eq!(pkg.get_part(PART_DOCUMENT), Some(text.as_slice()));
        assert_eq!(pkg.parts().count(), 1);
    }

    #[test]
    fn parts_that_stay_are_marked_as_the_old_language() {
        const NOTES: &str = "word/footnotes.xml";
        let turn = |from: &str, to: &str, defaults: &str| {
            let mut pkg = Package::new();
            pkg.set_part(
                PART_DOCUMENT,
                wrap("document", r#"<w:lang w:val="en-GB"/>"#),
            );
            let rels = r#"<Relationships><Relationship Type="x/footnotes" Target="footnotes.xml"/></Relationships>"#;
            pkg.set_part(crate::ns::PART_DOCUMENT_RELS, rels.as_bytes().to_vec());
            let latin =
                r#"<w:style w:styleId="Latin"><w:rPr><w:lang w:val="la-Latn"/></w:rPr></w:style>"#;
            pkg.set_part(PART_STYLES, wrap("styles", &format!("{defaults}{latin}")));
            let notes = concat!(
                "<w:r><w:footnoteRef/></w:r><w:r><w:t>a</w:t></w:r>",
                r#"<w:r><w:rPr><w:b/><w:lang w:val="fr-FR"/></w:rPr><w:t>b</w:t></w:r>"#,
                r#"<w:r><w:rPr><w:rStyle w:val="Latin"/></w:rPr><w:t>c</w:t></w:r>"#,
            );
            pkg.set_part(NOTES, wrap("footnotes", notes));
            set_language(&mut pkg, Some(from), to, &[NOTES.to_string()]).unwrap();
            let doc = String::from_utf8(pkg.get_part(PART_DOCUMENT).unwrap().to_vec()).unwrap();
            assert_eq!(doc.contains(to), !is_right_to_left(to));
            (
                pkg.get_part(NOTES).unwrap().to_vec(),
                wrap("footnotes", notes),
            )
        };
        let marked = |notes: Vec<u8>, tag: &str| {
            let mark = format!(r#"<w:r><w:rPr><w:lang w:val="{tag}"/></w:rPr><w:t>a"#);
            String::from_utf8(notes)
                .unwrap()
                .replace("<w:r><w:t>a", &mark)
        };
        let british = DEFAULTS.replace("en-US", "en-GB");
        let (after, before) = turn("en-US", "de-DE", &british);
        assert_eq!(String::from_utf8(after).unwrap(), marked(before, "en-GB"));
        let (after, before) = turn("en-US", "de-DE", "");
        assert_eq!(String::from_utf8(after).unwrap(), marked(before, "en-US"));
        // Latin text next to Hebrew text keeps its default.
        let (after, before) = turn("en-US", "he-IL", DEFAULTS);
        assert_eq!(after, before);
    }
}
