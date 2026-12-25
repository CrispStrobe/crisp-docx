//! The links of a paragraph: which words lead where.

use std::collections::HashSet;
use std::ops::Range;

use crate::emphasis::{each_run, run_text, text_of};
use crate::error::Result;
use crate::ns::PART_DOCUMENT;
use crate::package::Package;
use crate::steps::{ordered_child, Cx, RPR_ORDER};
use crate::story::{each_paragraph, each_paragraph_mut, related_parts, Story};
use crate::xml_tree::{escape, unescape, Document, Elem, Node};

/// The namespace of `r:id`, as most programs write it and as "Strict Open XML".
/// The types of relationships start with it.
const RELATIONS: [&str; 2] = [
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
    "http://purl.oclc.org/ooxml/officeDocument/relationships",
];
const PACKAGE_RELATIONS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
/// What a link has besides its target.
const EXTRAS: [&str; 3] = ["tooltip", "tgtFrame", "docLocation"];

/// The linked places of a paragraph, for one with the same text. Links without text,
/// such as those of images, are not part of it.
#[derive(Debug, Clone)]
pub struct Links {
    /// Without white space, whose amount can differ.
    text: String,
    /// `None` if there are links that are not understood, such as those by fields.
    links: Option<Vec<Link>>,
}

#[derive(Debug, Clone)]
struct Link {
    /// The characters of [`Links::text`].
    range: Range<usize>,
    url: Option<String>,
    /// A bookmark, or a place in the page at `url`.
    anchor: Option<String>,
    extras: Vec<(&'static str, String)>,
    /// Whether the words have a character style, as links usually do.
    has_style: bool,
}

impl Link {
    fn leads_to(&self, other: &Link) -> bool {
        // Word adds the slash to addresses that are nothing but a host.
        let url = |link: &Link| {
            link.url
                .as_ref()
                .map(|u| u.trim_end_matches('/').to_owned())
        };
        url(self) == url(other) && self.anchor == other.anchor
    }
}

/// The same words lead to the same places. Links that are not understood never do.
impl PartialEq for Links {
    fn eq(&self, other: &Self) -> bool {
        let (Some(links), Some(others)) = (&self.links, &other.links) else {
            return false;
        };
        let mut pairs = links.iter().zip(others);
        self.text == other.text
            && links.len() == others.len()
            && pairs.all(|(a, b)| a.range == b.range && a.leads_to(b))
    }
}

impl Links {
    /// Whether no word is linked.
    pub fn is_empty(&self) -> bool {
        self.links.as_ref().is_some_and(Vec::is_empty)
    }

    fn of(p: &Elem, relations: &Relations) -> Self {
        let mut all = String::new();
        let mut links = Some(Vec::<Link>::new());
        let mut is_next_to_link = false;
        for child in p.elems() {
            let start = all.chars().count();
            let own_text = text_in(child);
            let text = own_text.replace(char::is_whitespace, "");
            all += &text;
            if child.name != b"w:hyperlink" {
                is_next_to_link &= own_text.is_empty();
                if has_other_link(child) {
                    links = None;
                }
                continue;
            }
            if text.is_empty() {
                continue;
            }
            let link = relations.link(child, start..start + text.chars().count());
            match (&mut links, link) {
                (Some(links), Some(link)) if !child.elems().any(has_other_link) => {
                    match links.last_mut() {
                        // Some programs take links apart.
                        Some(last) if is_next_to_link && last.leads_to(&link) => {
                            last.range.end = link.range.end;
                        }
                        _ => links.push(link),
                    }
                }
                _ => links = None,
            }
            is_next_to_link = true;
        }
        Links { text: all, links }
    }
}

impl Story {
    /// The links of the paragraphs, in the order of [`Story::texts`] and without the
    /// descriptions. Charts have none. `pkg` has the addresses.
    pub fn links(&self, pkg: &Package) -> Result<Vec<Links>> {
        let relations = Relations::of(pkg, self)?;
        let mut out = Vec::new();
        each_paragraph(self.root(), &mut |p| out.push(Links::of(p, &relations)));
        Ok(out)
    }

    /// Link the same words as in other paragraphs with these texts, and no others.
    /// Paragraphs with another text stay as they are, and so do those where a link
    /// would lead to a bookmark that this document does not have.
    pub fn set_links(&mut self, pkg: &mut Package, links: &[Option<Links>]) -> Result<()> {
        if links.iter().all(Option::is_none) {
            return Ok(());
        }
        let cx = self.names();
        let mut relations = Relations::of(pkg, self)?;
        let bookmarks = bookmarks(pkg)?;
        let style = LinkStyle::of(pkg)?;
        let mut index = 0;
        each_paragraph_mut(self.root_mut(), &mut |p| {
            if let Some(Some(new)) = links.get(index) {
                let old = Links::of(p, &relations);
                let is_dead = |link: &Link| match (&link.url, &link.anchor) {
                    (None, Some(anchor)) => anchor != "_top" && !bookmarks.contains(anchor),
                    _ => false,
                };
                let known = new.links.as_ref().filter(|l| !l.iter().any(is_dead));
                if let Some(links) = known {
                    if old.links.is_some() && old.text == new.text && old != *new {
                        if let Some(children) = write(p, &cx, links, &mut relations, &style) {
                            p.children = children;
                        }
                    }
                }
            }
            index += 1;
        });
        relations.save(pkg);
        Ok(())
    }
}

/// The text of a child of a paragraph.
fn text_in(child: &Elem) -> String {
    if child.name == b"w:r" {
        return run_text(child);
    }
    let mut out = String::new();
    if crate::emphasis::is_container(child) {
        each_run(child, &mut |run| out += &run_text(run));
    }
    out
}

/// Whether there is a link in the element that is not a child of the paragraph, or
/// one by a field.
fn has_other_link(e: &Elem) -> bool {
    let is_field = |text: &str| text.trim_start().starts_with("HYPERLINK");
    match e.name.as_slice() {
        // It has paragraphs of its own.
        b"w:txbxContent" => false,
        b"w:hyperlink" => true,
        b"w:instrText" => is_field(&e.text()),
        b"w:fldSimple" if is_field(&unescape(e.attr(b"w:instr").unwrap_or_default())) => true,
        _ => e.elems().any(has_other_link),
    }
}

/// The children of `p` with `links` in place of the old ones, or `None` if they
/// cannot be placed, for example half in a field.
fn write(
    p: &Elem,
    cx: &Cx,
    links: &[Link],
    relations: &mut Relations,
    style: &LinkStyle,
) -> Option<Vec<Node>> {
    let mut all = String::new();
    each_run(p, &mut |run| all += &run_text(run));
    let visible = all.chars().enumerate().filter(|(_, c)| !c.is_whitespace());
    let visible: Vec<usize> = visible.map(|(i, _)| i).collect();
    let range = |link: &Link| visible[link.range.start]..visible[link.range.end - 1] + 1;
    let ranges: Vec<Range<usize>> = links.iter().map(range).collect();
    let cuts: Vec<usize> = ranges.iter().flat_map(|r| [r.start, r.end]).collect();

    // The children without the old links, each with the place where its text ends.
    let mut parts: Vec<(Node, usize)> = Vec::new();
    let mut at = 0;
    let mut add = |node: Node, was_link: bool| {
        let run = match node {
            Node::Elem(e) if e.name == b"w:r" => e,
            Node::Elem(e) => {
                at += text_in(&e).chars().count();
                return parts.push((Node::Elem(e), at));
            }
            other => return parts.push((other, at)),
        };
        for mut run in cut(run, at, &cuts) {
            let start = at;
            at += run_text(&run).chars().count();
            let mut links = links.iter().zip(&ranges);
            let link = links.find(|(_, r)| r.start <= start && at <= r.end && start < at);
            match link {
                Some((link, _)) if !was_link && link.has_style => style.add(&mut run, cx),
                None if was_link => style.remove(&mut run),
                _ => {}
            }
            parts.push((Node::Elem(run), at));
        }
    };
    for node in &p.children {
        match node {
            Node::Elem(e) if e.name == b"w:hyperlink" && !text_in(e).trim().is_empty() => {
                e.children.iter().for_each(|node| add(node.clone(), true));
            }
            node => add(node.clone(), false),
        }
    }

    let mut out: Vec<Node> = Vec::new();
    let mut parts = parts.into_iter().peekable();
    let mut at = 0;
    for (link, range) in links.iter().zip(ranges) {
        while let Some((node, end)) = parts.next_if(|(_, end)| *end <= range.start) {
            out.push(node);
            at = end;
        }
        // What has no text stays outside, unless it is between the words.
        let (mut inside, mut after) = (Vec::new(), Vec::new());
        while let Some((node, end)) = parts.next_if(|(_, end)| *end <= range.end) {
            if end > at {
                inside.append(&mut after);
                inside.push(node);
                at = end;
            } else {
                after.push(node);
            }
        }
        if at != range.end || inside.is_empty() || !can_be_linked(&inside) {
            return None;
        }
        out.push(Node::Elem(relations.element(link, cx, inside)));
        out.append(&mut after);
    }
    out.extend(parts.map(|(node, _)| node));
    Some(out)
}

/// Whether the nodes have whole fields only and no link.
fn can_be_linked(nodes: &[Node]) -> bool {
    fn fields(e: &Elem, open: &mut i32) -> bool {
        if e.name == b"w:fldChar" {
            match e.attr(b"w:fldCharType") {
                Some(b"begin") => *open += 1,
                Some(b"end") => *open -= 1,
                _ => return *open > 0,
            }
        }
        *open >= 0 && e.name != b"w:hyperlink" && e.elems().all(|e| fields(e, open))
    }
    let mut open = 0;
    let mut elems = nodes.iter().filter_map(|node| match node {
        Node::Elem(e) => Some(e),
        _ => None,
    });
    elems.all(|e| fields(e, &mut open)) && open == 0
}

/// The run, whose text starts at `start`, divided at `cuts`.
fn cut(run: Elem, start: usize, cuts: &[usize]) -> Vec<Elem> {
    let end = start + run_text(&run).chars().count();
    if !cuts.iter().any(|cut| (start + 1..end).contains(cut)) {
        return vec![run];
    }
    let mut empty = run.clone();
    empty
        .children
        .retain(|n| matches!(n, Node::Elem(e) if e.name == b"w:rPr"));
    let mut out = vec![empty.clone()];
    let mut at = start;
    for node in run.children {
        let text = match &node {
            Node::Elem(e) if e.name == b"w:rPr" => continue,
            Node::Elem(e) => text_of(e),
            _ => String::new(),
        };
        let mut pieces = vec![String::new()];
        for c in text.chars() {
            if at > start && cuts.contains(&at) {
                pieces.push(String::new());
            }
            pieces.last_mut().expect("not empty").push(c);
            at += 1;
        }
        let is_whole = pieces.len() == 1;
        for (i, piece) in pieces.iter().enumerate() {
            if i > 0 {
                out.push(empty.clone());
            }
            if piece.is_empty() && !is_whole {
                continue;
            }
            // Only `w:t` has more than one character.
            let part = if is_whole || !matches!(&node, Node::Elem(e) if e.name == b"w:t") {
                node.clone()
            } else {
                let mut e = Elem::new(b"w:t".to_vec());
                e.set_attr(b"xml:space", "preserve");
                e.children.push(Node::Text(escape(piece).into_bytes()));
                Node::Elem(e)
            };
            out.last_mut().expect("not empty").children.push(part);
        }
    }
    out
}

/// The names of all bookmarks in the text.
fn bookmarks(pkg: &Package) -> Result<HashSet<String>> {
    fn collect(e: &Elem, out: &mut HashSet<String>) {
        if e.name == b"w:bookmarkStart" {
            out.extend(e.attr(b"w:name").map(unescape));
        }
        e.elems().for_each(|e| collect(e, out));
    }
    let mut out = HashSet::new();
    for part in Story::parts(pkg)? {
        collect(Story::open(pkg, &part)?.root(), &mut out);
    }
    Ok(out)
}

/// The character styles that the document has for links.
struct LinkStyle {
    /// That of links, then that of visited ones.
    ids: Vec<String>,
}

impl LinkStyle {
    fn of(pkg: &Package) -> Result<Self> {
        let mut ids = Vec::new();
        for part in related_parts(pkg, PART_DOCUMENT, &["styles"])? {
            let doc = Document::parse(pkg.get_part(&part).unwrap_or_default(), &part)?;
            for name in ["Hyperlink", "FollowedHyperlink"] {
                let is_it = |e: &&Elem| {
                    let own = e.child(b"w:name").and_then(|n| n.attr(b"w:val"));
                    e.attr(b"w:type") == Some(b"character")
                        && own.is_some_and(|own| unescape(own).eq_ignore_ascii_case(name))
                };
                let style = doc.root.elems().find(is_it);
                ids.extend(style.and_then(|e| e.attr(b"w:styleId")).map(unescape));
            }
        }
        Ok(LinkStyle { ids })
    }

    fn add(&self, run: &mut Elem, cx: &Cx) {
        if run.child(b"w:rPr").is_none() {
            let props = Node::Elem(Elem::new(cx.n("rPr")));
            run.children.insert(0, props);
        }
        let Some(props) = run.child_mut(b"w:rPr") else {
            return;
        };
        if props.child(b"w:rStyle").is_some() {
            return;
        }
        if let Some(id) = self.ids.first() {
            ordered_child(props, cx, "rStyle", RPR_ORDER).set_attr(b"w:val", id);
            return;
        }
        for (name, value) in [("color", "0563C1"), ("u", "single")] {
            if props.child(&cx.n(name)).is_none() {
                ordered_child(props, cx, name, RPR_ORDER).set_attr(b"w:val", value);
            }
        }
    }

    fn remove(&self, run: &mut Elem) {
        let is_own = |e: &Elem| {
            let id = unescape(e.attr(b"w:val").unwrap_or_default());
            e.name == b"w:rStyle" && self.ids.contains(&id)
        };
        if let Some(props) = run.child_mut(b"w:rPr") {
            props
                .children
                .retain(|n| !matches!(n, Node::Elem(e) if is_own(e)));
        }
    }
}

/// The relationships of a part, which have the addresses of its links.
struct Relations {
    part: String,
    doc: Option<Document>,
    /// The attribute with the id of a relationship, usually `r:id`.
    id: Option<Vec<u8>>,
    is_strict: bool,
    is_changed: bool,
}

impl Relations {
    fn of(pkg: &Package, story: &Story) -> Result<Self> {
        let (folder, file) = story.part().rsplit_once('/').unwrap_or(("", story.part()));
        let part = format!("{folder}/_rels/{file}.rels");
        let part = part.trim_start_matches('/').to_owned();
        let doc = pkg.get_part(&part);
        let doc = doc.map(|bytes| Document::parse(bytes, &part)).transpose()?;
        let prefix = |ns: &str| story.prefix_for(ns.as_bytes());
        let strict = prefix(RELATIONS[1]);
        let is_strict = strict.is_some();
        let id = strict.or_else(|| prefix(RELATIONS[0]));
        Ok(Relations {
            part,
            doc,
            id: id.map(|prefix| [&prefix[..], b":id"].concat()),
            is_strict,
            is_changed: false,
        })
    }

    fn all(&self) -> impl Iterator<Item = &Elem> {
        self.doc.iter().flat_map(|doc| doc.root.elems())
    }

    /// What a `w:hyperlink` is, or `None` if it is not understood.
    fn link(&self, e: &Elem, range: Range<usize>) -> Option<Link> {
        let own = |name: &str| e.attr(format!("w:{name}").as_bytes()).map(unescape);
        let id = self.id.as_ref().and_then(|name| e.attr(name));
        let url = match id.or_else(|| e.attr(b"r:id")).filter(|id| !id.is_empty()) {
            Some(id) => {
                let relation = self.all().find(|r| r.attr(b"Id") == Some(id))?;
                if relation.attr(b"TargetMode") != Some(b"External") {
                    return None;
                }
                Some(unescape(relation.attr(b"Target")?))
            }
            None => None,
        };
        let anchor = own("anchor").filter(|a| !a.is_empty());
        if url.is_none() && anchor.is_none() {
            return None;
        }
        let extras = EXTRAS.iter().filter_map(|&name| Some((name, own(name)?)));
        let mut has_style = false;
        each_run(e, &mut |run| {
            let style = run.child(b"w:rPr").and_then(|p| p.child(b"w:rStyle"));
            has_style |= style.is_some();
        });
        Some(Link {
            range,
            url,
            anchor,
            extras: extras.collect(),
            has_style,
        })
    }

    fn element(&mut self, link: &Link, cx: &Cx, children: Vec<Node>) -> Elem {
        let mut e = Elem::new(cx.n("hyperlink"));
        if let Some(url) = &link.url {
            let id = self.id_of(url);
            let name = self.id.clone().unwrap_or_else(|| {
                e.set_attr(b"xmlns:r", RELATIONS[usize::from(self.is_strict)]);
                b"r:id".to_vec()
            });
            e.set_attr(&name, &id);
        }
        let mut put = |name: &str, value: &str| e.set_attr(&cx.n(name), value);
        if let Some(anchor) = &link.anchor {
            put("anchor", anchor);
        }
        for (name, value) in &link.extras {
            put(name, value);
        }
        put("history", "1");
        e.children = children;
        e
    }

    /// The id of the relationship with this address, a new one if there is none.
    fn id_of(&mut self, url: &str) -> String {
        let attr = |e: &Elem, name: &[u8]| unescape(e.attr(name).unwrap_or_default());
        let is_it = |e: &&Elem| {
            attr(e, b"Type").ends_with("/hyperlink")
                && attr(e, b"TargetMode") == "External"
                && attr(e, b"Target") == url
        };
        if let Some(found) = self.all().find(is_it) {
            return attr(found, b"Id");
        }
        let used: HashSet<String> = self.all().map(|e| attr(e, b"Id")).collect();
        let mut new = (used.len() + 1..).map(|n| format!("rId{n}"));
        let id = new.find(|id| !used.contains(id)).expect("endless");
        let is_strict = self.is_strict;
        let doc = self.doc.get_or_insert_with(empty_relations);
        let prefix = doc.root.prefix().to_vec();
        let mut name = b"Relationship".to_vec();
        if !prefix.is_empty() {
            name = [&prefix[..], b":", &name[..]].concat();
        }
        let mut e = Elem::new(name);
        e.set_attr(b"Id", &id);
        let kind = format!("{}/hyperlink", RELATIONS[usize::from(is_strict)]);
        e.set_attr(b"Type", &kind);
        e.set_attr(b"Target", url);
        e.set_attr(b"TargetMode", "External");
        doc.root.children.push(Node::Elem(e));
        self.is_changed = true;
        id
    }

    fn save(&self, pkg: &mut Package) {
        if let (Some(doc), true) = (&self.doc, self.is_changed) {
            pkg.set_part(&self.part, doc.to_bytes());
        }
    }
}

fn empty_relations() -> Document {
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Relationships xmlns=\"{PACKAGE_RELATIONS}\"></Relationships>"
    );
    Document::parse(xml.as_bytes(), "relationships").expect("well-formed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ns::PART_DOCUMENT_RELS;

    const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    const STYLED: &str = r#"<w:rPr><w:rStyle w:val="a5"/></w:rPr>"#;

    /// A document with one paragraph, whose links `rId1` and so on lead to `urls`.
    fn package(paragraph: &str, urls: &[&str]) -> Package {
        let mut pkg = Package::new();
        let r = RELATIONS[0];
        let xml = format!(
            r#"<w:document xmlns:w="{W}" xmlns:r="{r}"><w:body><w:p>{paragraph}</w:p></w:body></w:document>"#
        );
        pkg.set_part(PART_DOCUMENT, xml.into_bytes());
        let mut rels = format!(
            r#"<Relationships xmlns="{PACKAGE_RELATIONS}"><Relationship Id="rId9" Type="{r}/styles" Target="styles.xml"/>"#
        );
        for (i, url) in urls.iter().enumerate() {
            let id = i + 1;
            rels += &format!(
                r#"<Relationship Id="rId{id}" Type="{r}/hyperlink" Target="{url}" TargetMode="External"/>"#
            );
        }
        rels += "</Relationships>";
        pkg.set_part(PART_DOCUMENT_RELS, rels.into_bytes());
        let styles = format!(
            r#"<w:styles xmlns:w="{W}"><w:style w:type="character" w:styleId="a5"><w:name w:val="Hyperlink"/></w:style></w:styles>"#
        );
        pkg.set_part("word/styles.xml", styles.into_bytes());
        pkg
    }

    fn links(pkg: &Package) -> Links {
        let story = Story::open(pkg, PART_DOCUMENT).unwrap();
        story.links(pkg).unwrap().pop().unwrap()
    }

    /// The paragraph of `to` with the links of `from`, and the relationships.
    fn moved(from: &Package, mut to: Package) -> (String, String) {
        let mut story = Story::open(&to, PART_DOCUMENT).unwrap();
        story.set_links(&mut to, &[Some(links(from))]).unwrap();
        story.save(&mut to);
        let text = |part| String::from_utf8(to.get_part(part).unwrap().to_vec()).unwrap();
        let xml = text(PART_DOCUMENT);
        let start = xml.find("<w:p>").unwrap() + 5;
        let end = xml.rfind("</w:p>").unwrap();
        (xml[start..end].to_string(), text(PART_DOCUMENT_RELS))
    }

    fn run(props: &str, text: &str) -> String {
        format!(r#"<w:r>{props}<w:t xml:space="preserve">{text}</w:t></w:r>"#)
    }

    fn link(attrs: &str, inside: &str) -> String {
        format!(r#"<w:hyperlink {attrs} w:history="1">{inside}</w:hyperlink>"#)
    }

    #[test]
    fn another_address_and_place() {
        let id = r#"r:id="rId1""#;
        let from = run("", "Mehr auf ")
            + &link(
                &format!(r#"{id} w:tooltip="Seite""#),
                &run(STYLED, "dieser Seite"),
            )
            + &run("", ".");
        let from = package(&from, &["https://example.org/de?a=1&amp;b=2"]);
        let to = run("", "Mehr ") + &link(id, &run(STYLED, "auf dieser")) + &run("", " Seite.");
        let to = package(&to, &["https://example.org/en"]);
        let (xml, rels) = moved(&from, to.clone());
        let expected = run("", "Mehr ")
            + &run("<w:rPr></w:rPr>", "auf ")
            + &link(
                r#"r:id="rId3" w:tooltip="Seite""#,
                &(run(STYLED, "dieser") + &run(STYLED, " Seite")),
            )
            + &run("", ".");
        assert_eq!(xml.replace("<w:rPr/>", "<w:rPr></w:rPr>"), expected);
        assert!(rels.contains(r#"Target="https://example.org/de?a=1&amp;b=2""#));
        // With another number of blanks.
        let spaced = run("", "Mehr  auf") + &link(id, &run(STYLED, "  dieser Seite "));
        let spaced = package(
            &(spaced + &run("", ".")),
            &["https://example.org/de?a=1&amp;b=2"],
        );
        let without_tooltip = xml.replace(r#" w:tooltip="Seite""#, "");
        assert_eq!(moved(&spaced, to.clone()).0, without_tooltip);
        // The same links once more change nothing.
        let same = moved(&to, to.clone());
        assert_eq!(same.0, moved(&package("", &[]), to).0);
    }

    #[test]
    fn added_and_removed() {
        let plain = run("", "Siehe hier und da");
        let two = |first: &str, second: &str| {
            run("", "Siehe ")
                + &link(&format!("r:id=\"{first}\""), &run(STYLED, "hier"))
                + &run("", " und ")
                + &link(&format!("r:id=\"{second}\""), &run(STYLED, "da"))
        };
        let from = package(
            &two("rId1", "rId2"),
            &["http://a.example/", "http://b.example/"],
        );
        // One of the addresses is known already.
        let to = package(&plain, &["http://b.example/"]);
        assert_eq!(moved(&from, to).0, two("rId3", "rId1"));
        let (xml, _) = moved(&package(&plain, &[]), from);
        assert!(!xml.contains("hyperlink") && !xml.contains("a5"), "{xml}");
    }

    #[test]
    fn equal_links() {
        let one = |url, inside: &str| links(&package(&link(r#"r:id="rId1""#, inside), &[url]));
        let first = one("http://a.example", &run("", "eins"));
        // Word adds the slash, and takes the text apart.
        let parts = run("", "ei") + &run(STYLED, "ns");
        assert!(first == one("http://a.example/", &parts));
        assert!(first != one("http://b.example", &run("", "eins")));
        assert!(first != links(&package(&run("", "eins"), &[])));
        assert!(!first.is_empty());
        // Two links to the same page stay two.
        let id = r#"r:id="rId1""#;
        let two = |between: &str| {
            let two = link(id, &run("", "ei")) + between + &link(id, &run("", "ns"));
            links(&package(&two, &["http://a.example"]))
        };
        assert!(first == two("") && first != two(&run("", " ")));
    }

    #[test]
    fn bookmarks_have_to_exist() {
        let from = package(&link(r#"w:anchor="ziel""#, &run("", "dort")), &[]);
        let plain = run("", "dort");
        assert_eq!(moved(&from, package(&plain, &[])).0, plain);
        let mark = r#"<w:bookmarkStart w:id="0" w:name="ziel"/>"#;
        let (xml, _) = moved(&from, package(&format!("{mark}{plain}"), &[]));
        assert_eq!(xml, mark.to_owned() + &link(r#"w:anchor="ziel""#, &plain));
    }

    #[test]
    fn fields_stay_whole() {
        let field = |kind| format!(r#"<w:r><w:fldChar w:fldCharType="{kind}"/></w:r>"#);
        let id = r#"r:id="rId1""#;
        let from = |linked: &str, rest: &str| {
            package(
                &(link(id, &run("", linked)) + &run("", rest)),
                &["http://a.example/"],
            )
        };
        let to = run("", "S. ")
            + &field("begin")
            + "<w:r><w:instrText> PAGE </w:instrText></w:r>"
            + &field("separate")
            + &run("", "12")
            + &field("end")
            + &run("", " f");
        let set = |from| moved(&from, package(&to, &[])).0;
        assert_eq!(set(from("S. 12", " f")), to);
        let whole = set(from("S. 12 f", ""));
        assert_eq!(whole, link(r#"r:id="rId2""#, &to));
        // A link that is a field itself is not understood.
        let other = to.replace(" PAGE ", " HYPERLINK &quot;http://b.example/&quot; ");
        assert_eq!(moved(&from("S. 12 f", ""), package(&other, &[])).0, other);
    }

    #[test]
    fn images_and_missing_parts() {
        let id = r#"r:id="rId1""#;
        let image = link(id, "<w:r><w:drawing/></w:r>");
        let from = package(&link(id, &run(STYLED, "Bild")), &["http://a.example/"]);
        let mut to = package(&(image.clone() + &run("", "Bild")), &["http://b.example/"]);
        to.remove_part("word/styles.xml");
        let looks = r#"<w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr>"#;
        let expected = image + &link(r#"r:id="rId3""#, &run(looks, "Bild"));
        assert_eq!(moved(&from, to.clone()).0, expected);
        // Notes without a link have no relationships.
        to.remove_part(PART_DOCUMENT_RELS);
        let xml = to.get_part(PART_DOCUMENT).unwrap().to_vec();
        let xml = String::from_utf8(xml).unwrap().replace(id, "");
        to.set_part(PART_DOCUMENT, xml.into_bytes());
        let (_, rels) = moved(&from, to);
        assert!(rels.contains(r#"Id="rId1""#) && rels.contains("http://a.example/"));
    }
}
