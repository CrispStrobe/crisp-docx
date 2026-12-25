//! What is emphasized in a paragraph: bold, italic, underlined, colored and so on.

use crate::error::Result;
use crate::steps::{ordered_child, Cx, RPR_ORDER};
use crate::story::{each_paragraph, each_paragraph_mut, number_format_changes, Story};
use crate::xml_tree::{escape, unescape, Elem, Node};

/// Properties that are on or off, with the one for complex scripts that goes along.
const SWITCHES: [(&str, Option<&str>); 6] = [
    ("b", Some("bCs")),
    ("i", Some("iCs")),
    ("caps", None),
    ("smallCaps", None),
    ("strike", None),
    ("dstrike", None),
];
/// Properties with a value, and the attribute that has it.
const VALUES: [(&str, &str); 5] = [
    ("color", "w:val"),
    ("highlight", "w:val"),
    ("u", "w:val"),
    ("shd", "w:fill"),
    ("vertAlign", "w:val"),
];

/// The properties of a character with their values, `1` or `0` for the switches.
type Format = Vec<(&'static str, String)>;

/// The emphasized places of a paragraph, for one with the same text. Fonts and
/// sizes are not part of it, nor is what a style says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emphasis {
    /// Without the white space around it.
    text: String,
    formats: Vec<Format>,
}

impl Emphasis {
    fn of(p: &Elem) -> Self {
        let mut chars: Vec<(char, Format)> = Vec::new();
        each_run(p, &mut |run| {
            let format = run.child(b"w:rPr").map(read).unwrap_or_default();
            chars.extend(run_text(run).chars().map(|c| (c, format.clone())));
        });
        let is_space = |(c, _): &(char, Format)| c.is_whitespace();
        let start = chars.iter().take_while(|c| is_space(c)).count();
        let end = chars.iter().rev().take_while(|c| is_space(c)).count();
        let end = (chars.len() - end).max(start);
        let (text, formats) = chars.drain(start..end).unzip();
        Emphasis { text, formats }
    }

    /// Whether all words have the same format.
    pub fn is_even(&self) -> bool {
        let chars = self.text.chars().zip(&self.formats);
        let mut formats = chars.filter(|(c, _)| !c.is_whitespace()).map(|(_, f)| f);
        let first = formats.next();
        formats.all(|format| Some(format) == first)
    }

    /// The formats for the characters of `text`, or `None` if it is another one.
    /// How many blanks are between the words does not matter.
    fn formats_for(&self, text: &str) -> Option<Vec<&Format>> {
        let mut own = self.text.chars().zip(&self.formats).peekable();
        let mut out: Vec<&Format> = Vec::new();
        for c in text.chars() {
            let format = if c.is_whitespace() {
                match own.next_if(|(c, _)| c.is_whitespace()) {
                    Some((_, format)) => format,
                    None => out.last()?,
                }
            } else {
                while own.next_if(|(c, _)| c.is_whitespace()).is_some() {}
                let (same, format) = own.next()?;
                (same == c).then_some(format)?
            };
            out.push(format);
        }
        own.next().is_none().then_some(out)
    }
}

impl Story {
    /// What is emphasized in the paragraphs, in the order of [`Story::texts`] and
    /// without the descriptions. Charts have none.
    pub fn emphasis(&self) -> Vec<Emphasis> {
        let mut out = Vec::new();
        each_paragraph(self.root(), &mut |p| out.push(Emphasis::of(p)));
        out
    }

    /// Emphasize the same places as in other paragraphs with these texts, and no
    /// others. Paragraphs with another text stay as they are.
    pub fn set_emphasis(&mut self, emphasis: &[Option<Emphasis>]) -> Result<()> {
        let cx = self.names();
        let mut index = 0;
        each_paragraph_mut(self.root_mut(), &mut |p| {
            if let Some(Some(new)) = emphasis.get(index) {
                let old = Emphasis::of(p);
                let formats = new.formats_for(&old.text);
                let formats = formats.filter(|new| !new.iter().copied().eq(&old.formats));
                if let Some(formats) = formats {
                    let mut text = String::new();
                    each_run(p, &mut |run| text += &run_text(run));
                    let lead = text.chars().take_while(|c| c.is_whitespace()).count();
                    let lead = std::iter::repeat_with(|| None).take(lead);
                    let formats = formats.into_iter().map(Some);
                    write(p, &cx, &mut lead.chain(formats).fuse());
                }
            }
            index += 1;
        });
        number_format_changes(self.root_mut());
        Ok(())
    }
}

/// Elements with runs of the paragraph itself. Text boxes have paragraphs of their own.
pub(crate) fn is_container(e: &Elem) -> bool {
    matches!(
        e.name.as_slice(),
        b"w:sdt"
            | b"w:sdtContent"
            | b"w:hyperlink"
            | b"w:fldSimple"
            | b"w:ins"
            | b"w:moveTo"
            | b"w:smartTag"
            | b"w:customXml"
            | b"w:dir"
            | b"w:bdo"
    )
}

pub(crate) fn each_run(e: &Elem, visit: &mut impl FnMut(&Elem)) {
    for child in e.elems() {
        if child.name == b"w:r" {
            visit(child);
        } else if is_container(child) {
            each_run(child, visit);
        }
    }
}

pub(crate) fn run_text(run: &Elem) -> String {
    run.elems().map(text_of).collect()
}

/// The text of an element in a run, one character for a tab or a line break.
pub(crate) fn text_of(e: &Elem) -> String {
    match e.name.as_slice() {
        b"w:t" => e.text(),
        b"w:tab" => "\t".into(),
        b"w:cr" => "\n".into(),
        b"w:br" if !matches!(e.attr(b"w:type"), Some(b"page" | b"column")) => "\n".into(),
        b"w:noBreakHyphen" => "\u{2011}".into(),
        _ => String::new(),
    }
}

fn read(rpr: &Elem) -> Format {
    let value = |name: &str, attr: &str| {
        let e = rpr.child(format!("w:{name}").as_bytes())?;
        Some(e.attr(attr.as_bytes()).map(unescape))
    };
    let mut out = Format::new();
    for (name, _) in SWITCHES {
        if let Some(value) = value(name, "w:val") {
            let is_off = matches!(value.as_deref(), Some("0" | "false" | "off"));
            out.push((name, if is_off { "0" } else { "1" }.into()));
        }
    }
    for (name, attr) in VALUES {
        // Some programs write "auto" where there is no color.
        let value = value(name, attr).flatten().filter(|v| v != "auto");
        out.extend(value.map(|value| (name, value)));
    }
    out
}

fn set(rpr: &mut Elem, cx: &Cx, format: &Format) {
    let mut put = |name: &str, value: Option<&str>| match value {
        Some(value) => {
            let e = ordered_child(rpr, cx, name, RPR_ORDER);
            // The color of an underline, for example, belongs to the old value.
            e.attrs.clear();
            if name == "shd" {
                e.set_attr(b"w:val", "clear");
                e.set_attr(b"w:color", "auto");
                e.set_attr(b"w:fill", value);
            } else if value != "1" {
                e.set_attr(b"w:val", value);
            }
        }
        None => {
            let name = cx.n(name);
            rpr.children
                .retain(|n| !matches!(n, Node::Elem(e) if e.name == name));
        }
    };
    let value = |name: &str| {
        let found = format.iter().find(|(n, _)| *n == name);
        found.map(|(_, value)| value.as_str())
    };
    for (name, complex) in SWITCHES {
        put(name, value(name));
        if let Some(complex) = complex {
            put(complex, value(name));
        }
    }
    for (name, _) in VALUES {
        put(name, value(name));
    }
}

/// Give the characters in `e` their formats, `None` to leave one as it is.
fn write<'a>(e: &mut Elem, cx: &Cx, formats: &mut impl Iterator<Item = Option<&'a Format>>) {
    let mut out = Vec::with_capacity(e.children.len());
    for node in std::mem::take(&mut e.children) {
        match node {
            Node::Elem(run) if run.name == b"w:r" => split(run, cx, formats, &mut out),
            Node::Elem(mut child) => {
                if is_container(&child) {
                    write(&mut child, cx, formats);
                }
                out.push(Node::Elem(child));
            }
            other => out.push(other),
        }
    }
    e.children = out;
}

fn split<'a>(
    mut run: Elem,
    cx: &Cx,
    formats: &mut impl Iterator<Item = Option<&'a Format>>,
    out: &mut Vec<Node>,
) {
    let old = run.child(b"w:rPr").cloned();
    let old_format = old.as_ref().map(read).unwrap_or_default();
    run.children
        .retain(|n| !matches!(n, Node::Elem(e) if e.name == b"w:rPr"));
    // What is not text stays with the text before it.
    let mut parts: Vec<(Option<Format>, Vec<Node>)> = vec![(None, Vec::new())];
    let mut add = |format: Format, node: Node| match parts.last_mut() {
        Some((last, nodes)) if last.as_ref().map_or(true, |last| *last == format) => {
            *last = Some(format);
            nodes.push(node);
        }
        _ => parts.push((Some(format), vec![node])),
    };
    let mut last = old_format.clone();
    for node in std::mem::take(&mut run.children) {
        let text = match &node {
            Node::Elem(e) => text_of(e),
            _ => String::new(),
        };
        let mut pieces: Vec<(Format, String)> = Vec::new();
        for c in text.chars() {
            let format = formats.next().flatten().unwrap_or(&old_format);
            match pieces.last_mut() {
                Some((same, piece)) if same == format => piece.push(c),
                _ => pieces.push((format.clone(), c.to_string())),
            }
        }
        if let Some((format, _)) = pieces.last() {
            last.clone_from(format);
        }
        if pieces.len() < 2 {
            add(last.clone(), node);
            continue;
        }
        for (format, piece) in pieces {
            let mut e = Elem::new(b"w:t".to_vec());
            e.set_attr(b"xml:space", "preserve");
            e.children.push(Node::Text(escape(&piece).into_bytes()));
            add(format, Node::Elem(e));
        }
    }
    for (format, nodes) in parts {
        let mut part = run.clone();
        let mut rpr = old.clone().unwrap_or_else(|| Elem::new(b"w:rPr".to_vec()));
        if let Some(format) = format.filter(|format| *format != old_format) {
            set(&mut rpr, cx, &format);
        }
        if !rpr.children.is_empty() {
            part.children.push(Node::Elem(rpr));
        }
        part.children.extend(nodes);
        out.push(Node::Elem(part));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ns::PART_DOCUMENT;
    use crate::package::Package;

    const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

    fn story(paragraph: &str) -> Story {
        let mut pkg = Package::new();
        let xml = format!(
            r#"<w:document xmlns:w="{W}"><w:body><w:p>{paragraph}</w:p></w:body></w:document>"#
        );
        pkg.set_part(PART_DOCUMENT, xml.into_bytes());
        Story::open(&pkg, PART_DOCUMENT).unwrap()
    }

    /// `to` with the emphasis of `from`.
    fn moved(from: &str, to: &str) -> String {
        let mut story_to = story(to);
        let emphasis: Vec<_> = story(from).emphasis().into_iter().map(Some).collect();
        story_to.set_emphasis(&emphasis).unwrap();
        let mut pkg = Package::new();
        story_to.save(&mut pkg);
        let xml = String::from_utf8(pkg.get_part(PART_DOCUMENT).unwrap().to_vec()).unwrap();
        let start = xml.find("<w:p>").unwrap() + 5;
        xml[start..xml.rfind("</w:p>").unwrap()].to_string()
    }

    fn run(props: &str, text: &str) -> String {
        let rpr = match props {
            "" => String::new(),
            props => format!("<w:rPr>{props}</w:rPr>"),
        };
        format!(r#"<w:r>{rpr}<w:t xml:space="preserve">{text}</w:t></w:r>"#)
    }

    #[test]
    fn emphasized_words() {
        let from = run("", "Das ist ") + &run(r#"<w:b w:val="true"/>"#, "sehr") + &run("", " gut");
        let plain = run(r#"<w:sz w:val="20"/>"#, "Das ist sehr gut");
        let expected = run(r#"<w:sz w:val="20"/>"#, "Das ist ")
            + &run(r#"<w:b/><w:bCs/><w:sz w:val="20"/>"#, "sehr")
            + &run(r#"<w:sz w:val="20"/>"#, " gut");
        assert_eq!(moved(&from, &plain), expected);
        // And the way back.
        let back = moved(&plain, &from);
        assert!(!back.contains("<w:b"), "{back}");
        assert_eq!(moved(&run("", "Etwas anderes"), &from), from);
        assert_eq!(moved(&from, &from), from);
        // With another number of blanks.
        let from = run("", "Das  ist") + &run("<w:b/>", "  sehr") + &run("", "\u{a0} gut");
        let bold_blank = moved(&from, &plain);
        assert!(bold_blank.contains("> sehr</w:t>"), "{bold_blank}");
    }

    #[test]
    fn values_and_places_in_links() {
        let props = r#"<w:highlight w:val="yellow"/><w:u w:val="double"/>"#;
        let from = run("", "Siehe ") + &run(props, "hier &amp; da");
        let to = format!(
            r#"{}<w:hyperlink w:anchor="a">{}</w:hyperlink><w:bookmarkEnd w:id="1"/>"#,
            run("", "  Siehe hier"),
            run("<w:i/>", " &amp; da ")
        );
        let expected = format!(
            r#"{}{}<w:hyperlink w:anchor="a">{}{}</w:hyperlink><w:bookmarkEnd w:id="1"/>"#,
            run("", "  Siehe "),
            run(props, "hier"),
            run(props, " &amp; da"),
            run("<w:i/>", " ")
        );
        assert_eq!(moved(&from, &to), expected);
    }

    #[test]
    fn colors() {
        let red = r#"<w:color w:val="C00000"/>"#;
        let shaded = r#"<w:shd w:val="clear" w:color="auto" w:fill="FFFF00"/>"#;
        let from = run(red, "Rot") + &run("", " und ") + &run(shaded, "gelb");
        let blue = r#"<w:color w:val="0000FF" w:themeColor="accent1"/>"#;
        assert_eq!(moved(&from, &run("", "Rot und gelb")), from);
        // The old color goes, also the one of the theme.
        assert_eq!(moved(&from, &run(blue, "Rot und gelb")), from);
        // The same colors, and none written out.
        let none = r#"<w:color w:val="auto"/><w:shd w:val="clear" w:fill="auto"/>"#;
        assert_eq!(moved(&run(none, "Rot"), &run("", "Rot")), run("", "Rot"));
        let plain_blue = run(r#"<w:color w:val="0000FF"/>"#, "Rot");
        assert_eq!(moved(&plain_blue, &run(blue, "Rot")), run(blue, "Rot"));
    }

    #[test]
    fn tabs_breaks_and_images_stay() {
        let from = run("", "a") + "<w:r><w:tab/></w:r>" + &run("<w:i/>", "b");
        let to = "<w:r><w:t>a</w:t><w:drawing/><w:tab/><w:t>b</w:t></w:r>";
        assert_eq!(
            moved(&from, to),
            "<w:r><w:t>a</w:t><w:drawing/><w:tab/></w:r>\
             <w:r><w:rPr><w:i/><w:iCs/></w:rPr><w:t>b</w:t></w:r>"
        );
    }

    #[test]
    fn even_paragraphs() {
        let even = |p: &str| story(p).emphasis()[0].is_even();
        assert!(even("") && even(&run("<w:b/>", "a")));
        assert!(even(&(run("", "a") + &run("<w:b/>", " ") + &run("", "b"))));
        assert!(!even(&(run("", "a") + &run("<w:b/>", "b"))));
        // An underline without a value is none.
        assert!(even(&(run("", "a") + &run("<w:u/>", "b"))));
    }
}
