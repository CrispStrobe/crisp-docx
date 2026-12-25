//! Content controls that show data from elsewhere in the package.
//!
//! The title on a cover page often is the title in the properties of the file.
//! When Word opens a document, it fills such controls with the data again, so
//! that a new text in the control is lost unless the data get it, too.

use crate::error::Result;
use crate::package::Package;
use crate::story::Story;
use crate::xml_tree::{escape, unescape, Document, Elem, Node};

/// Update the data that content controls show after their text has changed from
/// that in `before`. If the data are not found or were different, the control is
/// no longer bound to them and keeps its text.
pub fn update_bound_text(pkg: &mut Package, before: &Package) -> Result<()> {
    let old = controls(before)?;
    let new = controls(pkg)?;
    let mut changes: Vec<(&str, &str, &str)> = Vec::new();
    for (path, text) in &new {
        // The first counts, others may be part of a longer text.
        let known = changes.iter().any(|(p, ..)| p == path);
        let source = old.iter().find(|(p, _)| p == path);
        if let Some((_, source)) = source.filter(|(_, s)| !known && s != text) {
            changes.push((path, source, text));
        }
    }
    let stores: Vec<String> = pkg
        .parts()
        .map(|(name, _)| name.to_string())
        .filter(|name| {
            let custom = name.strip_prefix("customXml/item");
            name.starts_with("docProps/")
                || custom.is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
        })
        .collect();
    let mut unbound: Vec<&str> = Vec::new();
    for (path, source, text) in changes {
        let mut found = false;
        for store in &stores {
            let doc = pkg.get_part(store).map(|b| Document::parse(b, store));
            let Some(Ok(mut doc)) = doc else {
                continue;
            };
            let Some(data) = select(&mut doc.root, path) else {
                continue;
            };
            if data.elems().next().is_none() && plain(&data.text()) == *source {
                data.children = vec![Node::Text(escape(text).into_bytes())];
                pkg.set_part(store, doc.to_bytes());
                found = true;
                break;
            }
        }
        if !found {
            unbound.push(path);
        }
    }
    if !unbound.is_empty() {
        for part in Story::parts(pkg)? {
            let Some(bytes) = pkg.get_part(&part) else {
                continue;
            };
            let mut doc = Document::parse(bytes, &part)?;
            if unbind(&mut doc.root, &unbound) {
                pkg.set_part(&part, doc.to_bytes());
            }
        }
    }
    Ok(())
}

/// Translate the title in the properties of the file, which `TITLE` fields show, if
/// `translate` has a translation for it.
pub fn translate_title(
    pkg: &mut Package,
    translate: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    const CORE: &str = "docProps/core.xml";
    let Some(bytes) = pkg.get_part(CORE) else {
        return Ok(());
    };
    let mut doc = Document::parse(bytes, CORE)?;
    let Some(title) = select(&mut doc.root, "/coreProperties[1]/title[1]") else {
        return Ok(());
    };
    let text = title.text();
    let text = text.trim();
    if let Some(new) = Some(text).filter(|t| !t.is_empty()).and_then(translate) {
        title.children = vec![Node::Text(escape(&new).into_bytes())];
        pkg.set_part(CORE, doc.to_bytes());
    }
    Ok(())
}

/// Path and text of the bound controls.
fn controls(pkg: &Package) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for part in Story::parts(pkg)? {
        if let Some(bytes) = pkg.get_part(&part) {
            collect(&Document::parse(bytes, &part)?.root, &mut out);
        }
    }
    Ok(out)
}

fn collect(e: &Elem, out: &mut Vec<(String, String)>) {
    if e.name == b"w:sdt" {
        if let (Some(path), Some(content)) = (path(e), e.child(b"w:sdtContent")) {
            let mut text = String::new();
            add_text(content, &mut text);
            let text = plain(&text);
            if !text.is_empty() {
                out.push((path, text));
            }
        }
    }
    for child in e.elems() {
        collect(child, out);
    }
}

/// The path to the data of a control, unless it shows only a hint what to enter.
fn path(sdt: &Elem) -> Option<String> {
    let props = sdt.child(b"w:sdtPr")?;
    if props.child(b"w:showingPlcHdr").is_some() {
        return None;
    }
    let binding = props.elems().find(|e| e.local() == b"dataBinding")?;
    Some(unescape(binding.attr(b"w:xpath")?))
}

fn add_text(e: &Elem, out: &mut String) {
    match e.name.as_slice() {
        b"w:t" => out.push_str(&e.text()),
        b"w:br" | b"w:tab" | b"w:p" => out.push(' '),
        _ => {}
    }
    for child in e.elems() {
        add_text(child, out);
    }
}

/// Without line breaks and the like, which data and controls write differently.
fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The element at a path such as `/ns0:coreProperties[1]/ns1:title[1]`. Word
/// writes no other kind. Prefixes are not compared: the store has its own.
fn select<'a>(root: &'a mut Elem, path: &str) -> Option<&'a mut Elem> {
    let steps = path.trim().strip_prefix('/')?.split('/').map(|step| {
        let (name, index) = match step.split_once('[') {
            Some((name, index)) => (name, index.strip_suffix(']')?.parse().ok()?),
            None => (step, 1usize),
        };
        let name = name.rsplit(':').next()?;
        let is_name = !name.is_empty() && !name.contains(['@', '*', '(', '.']);
        is_name.then(|| Some((name.as_bytes().to_vec(), index.checked_sub(1)?)))?
    });
    let steps = steps.collect::<Option<Vec<_>>>()?;
    let ((first, _), rest) = steps.split_first()?;
    if root.local() != first.as_slice() {
        return None;
    }
    let mut at = root;
    for (name, index) in rest {
        let children = at.children.iter_mut().filter_map(|n| match n {
            Node::Elem(e) if e.local() == name.as_slice() => Some(e),
            _ => None,
        });
        at = children.into_iter().nth(*index)?;
    }
    Some(at)
}

fn unbind(e: &mut Elem, paths: &[&str]) -> bool {
    let mut changed = false;
    if e.name == b"w:sdt" && path(e).is_some_and(|p| paths.contains(&p.as_str())) {
        if let Some(props) = e.child_mut(b"w:sdtPr") {
            let is_binding = |n: &Node| matches!(n, Node::Elem(e) if e.local() == b"dataBinding");
            props.children.retain(|n| !is_binding(n));
            changed = true;
        }
    }
    for child in &mut e.children {
        if let Node::Elem(child) = child {
            changed |= unbind(child, paths);
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ns::PART_DOCUMENT;

    const TITLE: &str = "/ns1:coreProperties[1]/ns0:title[1]";
    const CORE: &str = "docProps/core.xml";

    fn control(path: &str, props: &str, text: &str) -> String {
        format!(
            r#"<w:sdt><w:sdtPr>{props}<w:dataBinding w:xpath="{path}" w:storeItemID="{{6C}}"/><w:text/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:sdtContent></w:sdt>"#
        )
    }

    fn package(body: &str, store: (&str, &str)) -> Package {
        let mut pkg = Package::new();
        let doc = format!("<w:document><w:body>{body}</w:body></w:document>");
        pkg.set_part(PART_DOCUMENT, doc.into_bytes());
        pkg.set_part(store.0, store.1.as_bytes().to_vec());
        pkg
    }

    fn part(pkg: &Package, name: &str) -> String {
        String::from_utf8(pkg.get_part(name).unwrap().to_vec()).unwrap()
    }

    /// The document and the store after `text` in the control has become `new`.
    fn update(path: &str, props: &str, text: &str, new: &str, store: (&str, &str)) -> [String; 2] {
        let before = package(&control(path, props, text), store);
        let mut after = package(&control(path, props, new), store);
        update_bound_text(&mut after, &before).unwrap();
        [part(&after, PART_DOCUMENT), part(&after, store.0)]
    }

    #[test]
    fn data_get_the_new_text() {
        let core = "<cp:coreProperties><dc:creator>Costs &amp; more</dc:creator><dc:title>Costs &amp; more</dc:title></cp:coreProperties>";
        let [doc, store] = update(
            TITLE,
            "",
            "Costs &amp; more",
            "Kosten &amp; mehr",
            (CORE, core),
        );
        assert!(doc.contains("dataBinding"));
        assert_eq!(
            store,
            core.replace("<dc:title>Costs &amp; more", "<dc:title>Kosten &amp; mehr")
        );

        let item = "<Page xmlns=\"x\"><Line>a</Line><Line>One\n two</Line></Page>";
        let store = ("customXml/item2.xml", item);
        let [_, store] = update("/p:Page[1]/p:Line[2]", "", "One two", "Eins zwei", store);
        assert_eq!(store, item.replace("One\n two", "Eins zwei"));
    }

    #[test]
    fn controls_without_such_data_are_no_longer_bound() {
        let core = "<cp:coreProperties><dc:title>Other</dc:title></cp:coreProperties>";
        for path in [
            TITLE,
            "/x:other[1]/x:title[1]",
            "/a/@b",
            "//title",
            "",
            "/a[0]",
        ] {
            let [doc, store] = update(path, "", "Costs", "Kosten", (CORE, core));
            assert!(!doc.contains("dataBinding"), "{path}");
            assert!(doc.contains("<w:text/>") && doc.contains("Kosten"));
            assert_eq!(store, core);
        }
    }

    #[test]
    fn what_did_not_change_stays_bound() {
        let core = "<cp:coreProperties><dc:title>Other</dc:title></cp:coreProperties>";
        let hint = "<w:showingPlcHdr/>";
        for (props, new) in [("", "Costs"), (hint, "Kosten")] {
            let [doc, store] = update(TITLE, props, "Costs", new, (CORE, core));
            assert!(doc.contains("dataBinding"));
            assert_eq!(store, core);
        }
    }

    #[test]
    fn the_title_of_the_file() {
        let core = "<cp:coreProperties><dc:title>Costs &amp; more</dc:title></cp:coreProperties>";
        let mut pkg = package("", (CORE, core));
        translate_title(&mut pkg, |_| None).unwrap();
        assert_eq!(part(&pkg, CORE), core);
        translate_title(&mut pkg, |t| {
            (t == "Costs & more").then(|| "<Kosten>".into())
        })
        .unwrap();
        assert!(part(&pkg, CORE).contains("<dc:title>&lt;Kosten&gt;</dc:title>"));
        for store in [(CORE, "<cp:coreProperties/>"), ("x.xml", "<x/>")] {
            let mut pkg = package("", store);
            translate_title(&mut pkg, |_| Some("Kosten".into())).unwrap();
            assert_eq!(part(&pkg, store.0), store.1);
        }
    }

    #[test]
    fn several_controls_share_their_data() {
        let core = "<cp:coreProperties><dc:title>Costs</dc:title></cp:coreProperties>";
        let two = |a: &str, b: &str| {
            let body = control(TITLE, "", a) + &control(TITLE, "", b);
            package(&body, (CORE, core))
        };
        let mut after = two("Kosten", "Die Kosten");
        update_bound_text(&mut after, &two("Costs", "Costs")).unwrap();
        assert_eq!(part(&after, CORE), core.replace("Costs", "Kosten"));
        assert_eq!(
            part(&after, PART_DOCUMENT).matches("dataBinding").count(),
            2
        );
    }
}
