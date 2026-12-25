//! Change the writing direction of a document, after a translation into or out
//! of Arabic, Hebrew and other right-to-left languages.
//!
//! Word keeps the direction in several places: `w:bidi` on a paragraph sets the
//! side it starts on (alignment, indents, tabs and list numbers follow), `w:rtl`
//! on a run the order of its characters and which half of its formatting counts
//! (`w:bCs` instead of `w:b` and so on), `w:bidiVisual` on a table the order of
//! its columns, and `w:bidi` on a section the order of text columns.

use crate::error::Result;
use crate::ns::{PART_DOCUMENT, PART_STYLES};
use crate::package::Package;
use crate::steps::{ordered_child, Cx, PPR_ORDER, RPR_ORDER, SECT_ORDER};
use crate::story::Story;
use crate::xml_tree::{escape, Document, Elem, Node};

/// The start of the schema's order; all other children follow.
const TBLPR_ORDER: &[&str] = &[
    "tblStyle",
    "tblpPr",
    "tblOverlap",
    "bidiVisual",
    "tblStyleRowBandSize",
    "tblStyleColBandSize",
    "tblW",
    "jc",
    "tblCellSpacing",
    "tblInd",
    "tblBorders",
    "shd",
    "tblLayout",
    "tblCellMar",
    "tblLook",
    "tblCaption",
    "tblDescription",
    "tblPrChange",
];

/// Formatting and what counts in its place in right-to-left runs.
const COMPLEX: [(&str, &str); 3] = [("b", "bCs"), ("i", "iCs"), ("sz", "szCs")];

/// Whether a language, given by its tag, is written from right to left.
pub fn is_right_to_left(tag: &str) -> bool {
    let tag = tag.to_ascii_lowercase();
    let mut parts = tag.split(['-', '_']);
    let language = parts.next().unwrap_or_default();
    // The script, if the tag names one: `az-Arab`, `ku-Latn`.
    match parts.next().filter(|p| p.len() == 4) {
        Some(script) => matches!(
            script,
            "arab" | "aran" | "hebr" | "syrc" | "thaa" | "nkoo" | "adlm" | "rohg"
        ),
        None => matches!(
            language,
            "ar" | "arc"
                | "ckb"
                | "dv"
                | "fa"
                | "he"
                | "iw"
                | "ks"
                | "nqo"
                | "prs"
                | "ps"
                | "sd"
                | "syr"
                | "ug"
                | "ur"
                | "yi"
        ),
    }
}

/// Set the writing direction of the paragraphs, tables and sections in the
/// parts of [`Story::parts`]. Paragraphs and tables only in letters of the other
/// direction stay as they are, for they are not translated.
pub fn set_direction(pkg: &mut Package, right_to_left: bool) -> Result<()> {
    for part in Story::parts(pkg)? {
        for drawing in Story::drawing_parts(pkg, &part)? {
            let bytes = pkg.get_part(&drawing).unwrap_or_default();
            let mut doc = Document::parse(bytes, &drawing)?;
            let cx = Cx::new(&doc);
            Direction { right_to_left, cx }.drawing(&mut doc.root);
            pkg.set_part(&drawing, doc.to_bytes());
        }
        let Some(bytes) = pkg.get_part(&part) else {
            continue;
        };
        let mut doc = Document::parse(bytes, &part)?;
        let cx = Cx::new(&doc);
        Direction { right_to_left, cx }.visit(&mut doc.root);
        pkg.set_part(&part, doc.to_bytes());
    }
    if let Some(bytes) = pkg.get_part(PART_STYLES) {
        let mut doc = Document::parse(bytes, PART_STYLES)?;
        let cx = Cx::new(&doc);
        Direction { right_to_left, cx }.styles(&mut doc.root);
        pkg.set_part(PART_STYLES, doc.to_bytes());
    }
    debug_assert!(pkg.get_part(PART_DOCUMENT).is_some());
    Ok(())
}

struct Direction {
    right_to_left: bool,
    cx: Cx,
}

impl Direction {
    /// The paragraphs in a chart or SmartArt.
    fn drawing(&self, e: &mut Elem) {
        if e.local() != b"p" {
            for node in &mut e.children {
                if let Node::Elem(child) = node {
                    self.drawing(child);
                }
            }
            return;
        }
        let texts = e.elems().flat_map(|r| r.elems());
        let texts = texts.filter(|t| t.local() == b"t");
        let text: Vec<char> = texts
            .flat_map(|t| t.text().chars().collect::<Vec<_>>())
            .collect();
        if text.is_empty() || !self.concerns(&text) {
            return;
        }
        let is_props = |n: &Node| matches!(n, Node::Elem(c) if c.local() == b"pPr");
        if !e.children.iter().any(is_props) {
            if !self.right_to_left {
                return;
            }
            let name = match e.prefix() {
                b"" => b"pPr".to_vec(),
                prefix => [prefix, b":pPr"].concat(),
            };
            e.children.insert(0, Node::Elem(Elem::new(name)));
        }
        for node in &mut e.children {
            if let Node::Elem(props) = node {
                if props.local() == b"pPr" {
                    match self.right_to_left {
                        true => props.set_attr(b"rtl", "1"),
                        false => props.remove_attr(b"rtl"),
                    }
                }
            }
        }
    }

    fn visit(&self, e: &mut Elem) {
        let is = |e: &Elem, name: &str| self.cx.n(name) == e.name;
        if is(e, "pPrChange") || is(e, "tblPrChange") || is(e, "sectPrChange") {
            return; // what was there before a tracked change
        }
        for node in &mut e.children {
            if let Node::Elem(child) = node {
                self.visit(child);
            }
        }
        if is(e, "sectPr") {
            self.set(e, "bidi", SECT_ORDER, self.right_to_left);
        } else if is(e, "tbl") {
            let mut text = Vec::new();
            self.each_text(e, true, &mut |t| text.extend(t.text().chars()));
            if self.concerns(&text) {
                if let Some(props) = e.child_mut(&self.cx.n("tblPr")) {
                    self.set(props, "bidiVisual", TBLPR_ORDER, self.right_to_left);
                }
            }
        } else if is(e, "p") {
            self.paragraph(e);
        }
    }

    /// Whether to turn something with this text.
    fn concerns(&self, text: &[char]) -> bool {
        let own = |&c: &char| c.is_alphabetic() && is_rtl_char(c) == self.right_to_left;
        text.iter().any(own) || !text.iter().any(|c| c.is_alphabetic())
    }

    fn paragraph(&self, p: &mut Elem) {
        let mut text = Vec::new();
        self.each_text(p, false, &mut |t| text.extend(t.text().chars()));
        if !self.concerns(&text) {
            return;
        }
        let ppr = self.cx.n("pPr");
        if self.right_to_left || p.child_index(&ppr).is_some() {
            if p.child_index(&ppr).is_none() {
                p.children.insert(0, Node::Elem(Elem::new(ppr.clone())));
                p.self_closing = false;
            }
            if let Some(ppr) = p.child_mut(&ppr) {
                self.set(ppr, "bidi", PPR_ORDER, self.right_to_left);
            }
        }
        // Numbers alone are written the same way in both directions.
        if text.iter().any(|&c| is_rtl_char(c)) || !self.right_to_left {
            let chars = right_to_left_chars(&text, self.right_to_left);
            self.runs(p, &mut chars.into_iter());
        }
    }

    /// Visit the `<w:t>` in `e`, without those of paragraphs inside unless
    /// `nested`.
    fn each_text(&self, e: &Elem, nested: bool, visit: &mut impl FnMut(&Elem)) {
        for child in e.elems() {
            if child.name == self.cx.n("t") {
                visit(child);
            } else if nested || child.name != self.cx.n("p") {
                self.each_text(child, nested, visit);
            }
        }
    }

    /// Mark the runs in `e`, in the order of [`Self::each_text`], and split
    /// those with text of both directions. `chars` says for each character
    /// whether it runs from right to left.
    fn runs(&self, e: &mut Elem, chars: &mut impl Iterator<Item = bool>) {
        let mut out = Vec::with_capacity(e.children.len());
        for node in std::mem::take(&mut e.children) {
            match node {
                Node::Elem(run) if run.name == self.cx.n("r") => self.split(run, chars, &mut out),
                Node::Elem(mut child) => {
                    if child.name != self.cx.n("p") {
                        self.runs(&mut child, chars);
                    }
                    out.push(Node::Elem(child));
                }
                other => out.push(other),
            }
        }
        e.children = out;
    }

    fn split(&self, mut run: Elem, chars: &mut impl Iterator<Item = bool>, out: &mut Vec<Node>) {
        let (t, rpr) = (self.cx.n("t"), self.cx.n("rPr"));
        if run.child_index(&t).is_none() {
            // Something like a ruby annotation may have runs in it.
            self.runs(&mut run, chars);
            out.push(Node::Elem(run));
            return;
        }
        let mut props = Elem::new(rpr.clone());
        if let Some(i) = run.child_index(&rpr) {
            if let Node::Elem(e) = run.children.remove(i) {
                props = e;
            }
        }
        // What is not text stays with the text before it.
        let mut parts: Vec<(Option<bool>, Vec<Node>)> = vec![(None, Vec::new())];
        for mut node in std::mem::take(&mut run.children) {
            let text = match &mut node {
                Node::Elem(e) if e.name == t => e.text(),
                Node::Elem(e) if e.name != self.cx.n("p") => {
                    self.runs(e, chars);
                    String::new()
                }
                _ => String::new(),
            };
            let mut pieces: Vec<(bool, String)> = Vec::new();
            for c in text.chars() {
                let rtl = chars.next().unwrap_or(false);
                match pieces.last_mut() {
                    Some((same, piece)) if *same == rtl => piece.push(c),
                    _ => pieces.push((rtl, c.to_string())),
                }
            }
            if pieces.is_empty() {
                parts.last_mut().expect("never empty").1.push(node);
            }
            for (rtl, piece) in pieces {
                let mut e = Elem::new(t.clone());
                e.set_attr(b"xml:space", "preserve");
                e.children.push(Node::Text(escape(&piece).into_bytes()));
                match parts.last_mut() {
                    Some((dir, nodes)) if dir.map_or(true, |d| d == rtl) => {
                        *dir = Some(rtl);
                        nodes.push(Node::Elem(e));
                    }
                    _ => parts.push((Some(rtl), vec![Node::Elem(e)])),
                }
            }
        }
        for (rtl, nodes) in parts {
            let mut part = run.clone();
            let mut props = props.clone();
            if let Some(rtl) = rtl {
                self.set(&mut props, "rtl", RPR_ORDER, rtl);
                if rtl {
                    self.complex(&mut props);
                }
            }
            if !props.children.is_empty() {
                part.children.push(Node::Elem(props));
            }
            part.children.extend(nodes);
            out.push(Node::Elem(part));
        }
    }

    /// Repeat formatting for right-to-left runs where it is missing.
    fn complex(&self, rpr: &mut Elem) {
        for (plain, complex) in COMPLEX {
            let val = self.cx.n("val");
            let Some(from) = rpr.child(&self.cx.n(plain)) else {
                continue;
            };
            let from = from.attr(&val).map(<[u8]>::to_vec);
            if rpr.child(&self.cx.n(complex)).is_none() {
                let to = ordered_child(rpr, &self.cx, complex, RPR_ORDER);
                to.attrs.extend(from.map(|v| (val, v)));
            }
        }
    }

    fn styles(&self, e: &mut Elem) {
        if e.name == self.cx.n("rPr") {
            if self.right_to_left {
                self.complex(e);
            } else {
                self.set(e, "rtl", RPR_ORDER, false);
            }
            return;
        }
        if !self.right_to_left && e.name == self.cx.n("pPr") {
            self.set(e, "bidi", PPR_ORDER, false);
        }
        if !self.right_to_left && e.name == self.cx.n("tblPr") {
            self.set(e, "bidiVisual", TBLPR_ORDER, false);
        }
        for node in &mut e.children {
            if let Node::Elem(child) = node {
                self.styles(child);
            }
        }
    }

    /// Switch a property on, or remove it.
    fn set(&self, props: &mut Elem, name: &str, order: &[&str], on: bool) {
        if on {
            // `w:val="0"` would switch it off.
            ordered_child(props, &self.cx, name, order).attrs.clear();
        } else {
            let name = self.cx.n(name);
            props
                .children
                .retain(|n| !matches!(n, Node::Elem(e) if e.name == name));
        }
    }
}

/// The blocks of Unicode for right-to-left scripts.
fn is_rtl_char(c: char) -> bool {
    matches!(c,
        '\u{0590}'..='\u{08FF}'
        | '\u{FB1D}'..='\u{FDFF}'
        | '\u{FE70}'..='\u{FEFE}'
        | '\u{10800}'..='\u{10FFF}'
        | '\u{1E800}'..='\u{1EFFF}')
}

/// For each character of a paragraph whether it belongs to right-to-left text.
/// Marks and spaces follow the direction of the paragraph, `rtl`: only those
/// inside a stretch of other letters, such as a name or an address, belong to it.
fn right_to_left_chars(text: &[char], rtl: bool) -> Vec<bool> {
    let mut out = vec![rtl; text.len()];
    // The last character so far of a stretch in the other direction.
    let mut last: Option<usize> = None;
    for (i, &c) in text.iter().enumerate() {
        let letter = c.is_alphabetic() || is_rtl_char(c);
        if letter && is_rtl_char(c) == rtl {
            last = None;
            continue;
        }
        let joins = match last {
            // Digits after a name belong to it: "Windows 11", "COVID-19".
            Some(before) if rtl => {
                let attached = matches!(c, '/' | '#' | '+' | '%' | '&' | '=' | '_' | '@' | '~');
                c.is_alphanumeric() || (attached && before + 1 == i)
            }
            _ => letter,
        };
        if joins {
            out[last.map_or(i, |before| before + 1)..=i].fill(!rtl);
            last = Some(i);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    fn turned(body: &str, styles: &str, right_to_left: bool) -> [String; 2] {
        let mut pkg = Package::new();
        let wrap = |root: &str, xml: &str| format!("<w:{root} {W}>{xml}</w:{root}>").into_bytes();
        pkg.set_part(PART_DOCUMENT, wrap("document", body));
        pkg.set_part(PART_STYLES, wrap("styles", styles));
        set_direction(&mut pkg, right_to_left).unwrap();
        [(PART_DOCUMENT, "document"), (PART_STYLES, "styles")].map(|(part, root)| {
            let xml = String::from_utf8(pkg.get_part(part).unwrap().to_vec()).unwrap();
            let xml = xml.strip_prefix(&format!("<w:{root} {W}>")).unwrap();
            let xml = xml.strip_suffix(&format!("</w:{root}>")).unwrap();
            xml.replace(r#" xml:space="preserve""#, "")
        })
    }

    #[test]
    fn languages() {
        for tag in ["ar-SA", "he", "fa_IR", "ur-PK", "az-Arab-IR", "yi"] {
            assert!(is_right_to_left(tag), "{tag}");
        }
        for tag in ["de-DE", "az-Latn-AZ", "ku-Latn", "hi-IN", "ja", ""] {
            assert!(!is_right_to_left(tag), "{tag}");
        }
    }

    #[test]
    fn letters_decide_about_the_marks_around_them() {
        let split = |s: &str, rtl: bool| {
            let text: Vec<char> = s.chars().collect();
            let mut out = String::new();
            let dirs = right_to_left_chars(&text, rtl);
            for (i, c) in text.iter().enumerate() {
                if i > 0 && dirs[i] != dirs[i - 1] {
                    out.push('|');
                }
                out.push(*c);
            }
            out
        };
        assert_eq!(
            split("גרסה 5 של Windows 11.", true),
            "גרסה 5 של |Windows 11|."
        );
        assert_eq!(
            split("ראו (https://a.org/b?c=1) או C++, ו־2 נוספים", true),
            "ראו (|https://a.org/b?c=1|) או |C++|, ו־2 נוספים"
        );
        assert_eq!(split("Word, Excel و PDF", true), "Word, Excel| و |PDF");
        assert_eq!(
            split("the word (שלום רב), 2 of", false),
            "the word (|שלום רב|), 2 of"
        );
    }

    #[test]
    fn paragraphs_runs_tables_and_sections() {
        let body = concat!(
            r#"<w:p><w:pPr><w:pStyle w:val="a"/><w:jc w:val="center"/></w:pPr>"#,
            r#"<w:r w:rsidR="1"><w:rPr><w:b/><w:sz w:val="20"/><w:lang w:val="x"/></w:rPr><w:t>שלום Word &amp; ok.</w:t><w:tab/></w:r></w:p>"#,
            r#"<w:tbl><w:tblPr><w:tblStyle w:val="t"/><w:tblW w:w="0"/></w:tblPr><w:tr><w:tc><w:p><w:r><w:t>5</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
            r#"<w:p><w:r><w:t>English</w:t></w:r></w:p>"#,
            r#"<w:sectPr><w:cols/><w:docGrid/></w:sectPr>"#,
        );
        let [doc, _] = turned(body, "", true);
        let bold =
            r#"<w:b/><w:bCs/><w:sz w:val="20"/><w:szCs w:val="20"/><w:rtl/><w:lang w:val="x"/>"#;
        let want = [
            r#"<w:p><w:pPr><w:pStyle w:val="a"/><w:bidi/><w:jc w:val="center"/></w:pPr>"#,
            &format!(r#"<w:r w:rsidR="1"><w:rPr>{bold}</w:rPr><w:t>שלום </w:t></w:r>"#),
            r#"<w:r w:rsidR="1"><w:rPr><w:b/><w:sz w:val="20"/><w:lang w:val="x"/></w:rPr><w:t>Word &amp; ok</w:t></w:r>"#,
            &format!(r#"<w:r w:rsidR="1"><w:rPr>{bold}</w:rPr><w:t>.</w:t><w:tab/></w:r></w:p>"#),
            r#"<w:tbl><w:tblPr><w:tblStyle w:val="t"/><w:bidiVisual/><w:tblW w:w="0"/></w:tblPr><w:tr><w:tc><w:p><w:pPr><w:bidi/></w:pPr><w:r><w:t>5</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
            // Not translated.
            r#"<w:p><w:r><w:t>English</w:t></w:r></w:p>"#,
            r#"<w:sectPr><w:cols/><w:bidi/><w:docGrid/></w:sectPr>"#,
        ]
        .concat();
        assert_eq!(doc, want);
        // Again changes nothing.
        assert_eq!(turned(&doc, "", true)[0], doc);
    }

    #[test]
    fn text_boxes_links_and_line_breaks_keep_their_place() {
        let inner = r#"<w:p><w:r><w:t>שתיים</w:t></w:r></w:p>"#;
        let body = format!(
            r#"<w:p><w:hyperlink><w:r><w:t>אחת A</w:t></w:r></w:hyperlink><w:r><w:pict>{inner}</w:pict></w:r><w:r><w:t>B</w:t><w:br/><w:t>שלוש</w:t></w:r></w:p>"#
        );
        let [doc, _] = turned(&body, "", true);
        let (ppr, rpr) = (
            "<w:pPr><w:bidi/></w:pPr>",
            "<w:r><w:rPr><w:rtl/></w:rPr><w:t>",
        );
        let want = format!(
            "<w:p>{ppr}<w:hyperlink>{rpr}אחת </w:t></w:r><w:r><w:t>A</w:t></w:r></w:hyperlink>\
             <w:r><w:pict><w:p>{ppr}{rpr}שתיים</w:t></w:r></w:p></w:pict></w:r>\
             <w:r><w:t>B</w:t><w:br/></w:r>{rpr}שלוש</w:t></w:r></w:p>"
        );
        assert_eq!(doc, want);
    }

    #[test]
    fn styles_and_the_way_back() {
        let styles = r#"<w:style><w:pPr><w:bidi/><w:jc w:val="both"/></w:pPr><w:rPr><w:i w:val="0"/><w:sz w:val="24"/></w:rPr></w:style>"#;
        let there = turned("<w:p/>", styles, true)[1].clone();
        let twins = r#"<w:i w:val="0"/><w:iCs w:val="0"/><w:sz w:val="24"/><w:szCs w:val="24"/>"#;
        assert!(there.contains(twins), "{there}");

        let body = concat!(
            r#"<w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>Hello</w:t></w:r></w:p>"#,
            r#"<w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>עוד</w:t></w:r></w:p>"#,
            r#"<w:tbl><w:tblPr><w:bidiVisual/></w:tblPr></w:tbl><w:sectPr><w:bidi/></w:sectPr>"#,
        );
        let [doc, styles] = turned(body, &there, false);
        let want = concat!(
            r#"<w:p><w:pPr></w:pPr><w:r><w:t>Hello</w:t></w:r></w:p>"#,
            r#"<w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>עוד</w:t></w:r></w:p>"#,
            r#"<w:tbl><w:tblPr></w:tblPr></w:tbl><w:sectPr></w:sectPr>"#,
        );
        assert_eq!(doc, want);
        assert!(!styles.contains("w:bidi"), "{styles}");
    }

    #[test]
    fn paragraphs_in_charts() {
        let rel = |kind: &str, target: &str| {
            format!(
                r#"<Relationships><Relationship Type="http://x/{kind}" Target="{target}"/></Relationships>"#
            )
        };
        let set = |body: &str, right_to_left: bool| {
            let mut pkg = Package::new();
            let chart = format!("<c:chartSpace>{body}</c:chartSpace>");
            for (part, xml) in [
                (PART_DOCUMENT, "<w:document/>".to_string()),
                (
                    "word/_rels/document.xml.rels",
                    rel("chart", "charts/chart1.xml"),
                ),
                ("word/charts/chart1.xml", chart),
            ] {
                pkg.set_part(part, xml.into_bytes());
            }
            set_direction(&mut pkg, right_to_left).unwrap();
            let xml = pkg.get_part("word/charts/chart1.xml").unwrap().to_vec();
            let xml = String::from_utf8(xml).unwrap();
            xml.replace("<c:chartSpace>", "")
                .replace("</c:chartSpace>", "")
        };
        let p = |props: &str, text: &str| format!("<a:p>{props}<a:r><a:t>{text}</a:t></a:r></a:p>");
        let rtl = "<a:pPr rtl=\"1\"/>";
        assert_eq!(set(&p("", "سلام"), true), p(rtl, "سلام"));
        assert_eq!(set(&p("<a:pPr/>", "سلام"), true), p(rtl, "سلام"));
        assert_eq!(set(&p("", "Peace"), true), p("", "Peace"));
        assert_eq!(set(&p(rtl, "Peace"), false), p("<a:pPr/>", "Peace"));
        assert_eq!(set(&p("", "Peace"), false), p("", "Peace"));
        assert_eq!(
            set("<a:p><a:endParaRPr/></a:p>", true),
            "<a:p><a:endParaRPr/></a:p>"
        );
    }
}
