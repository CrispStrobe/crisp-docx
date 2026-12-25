//! Text in charts and SmartArt.
//!
//! It is in parts of its own and in another markup than the paragraphs of the
//! document: titles and shapes have DrawingML paragraphs, the names of series
//! and categories are copies of cells of the workbook in the chart. The workbook
//! itself is not touched: Word shows the copies until someone edits the data.

use crate::xml_tree::{escape, Elem, Node};

/// Visit whatever has a text of its own, with the text: a paragraph, or a name of
/// a series or category. `\n` is a line break.
pub(crate) fn each_text(root: &mut Elem, visit: &mut impl FnMut(&mut Elem, String)) {
    walk(root, b"", visit);
}

fn walk(e: &mut Elem, parent: &[u8], visit: &mut impl FnMut(&mut Elem, String)) {
    let is_name = match e.local() {
        b"p" => return visit_paragraph(e, visit),
        // Names in charts, among numbers of the same form in `numCache`.
        b"strCache" | b"strLit" | b"multiLvlStrCache" | b"strDim" => {
            return each_name(e, visit);
        }
        b"v" => parent == b"txData" || parent == b"tx",
        _ => false,
    };
    if is_name {
        let text = e.text();
        return visit(e, text);
    }
    let name = e.local().to_vec();
    for child in &mut e.children {
        if let Node::Elem(child) = child {
            walk(child, &name, visit);
        }
    }
}

fn each_name(e: &mut Elem, visit: &mut impl FnMut(&mut Elem, String)) {
    let text = e.text();
    if matches!(e.local(), b"v" | b"pt") && !text.trim().is_empty() {
        return visit(e, text);
    }
    for child in &mut e.children {
        if let Node::Elem(child) = child {
            if child.local() != b"f" {
                each_name(child, visit);
            }
        }
    }
}

fn visit_paragraph(p: &mut Elem, visit: &mut impl FnMut(&mut Elem, String)) {
    let mut text = String::new();
    for child in p.elems() {
        match child.local() {
            b"r" => text.extend(child.elems().filter(|t| t.local() == b"t").map(Elem::text)),
            b"br" => text.push('\n'),
            // The value or the name of a point, which Word fills in, or a formula.
            b"fld" | b"m" | b"AlternateContent" => {
                text.clear();
                break;
            }
            _ => {}
        }
    }
    visit(p, text);
}

/// Replace what [`each_text`] found in `e`. The paragraph is formatted evenly like
/// its longest run.
pub(crate) fn set_text(e: &mut Elem, text: &str) {
    if e.local() != b"p" {
        e.children = vec![Node::Text(escape(text).into_bytes())];
        return;
    }
    let length = |r: &Elem| r.elems().map(|t| t.text().chars().count()).sum::<usize>();
    let runs: Vec<&Elem> = e.elems().filter(|r| r.local() == b"r").collect();
    // `max_by_key` takes the last of several, the first run is the better one.
    let Some(run) = runs.into_iter().rev().max_by_key(|r| length(r)).cloned() else {
        return;
    };
    let prefixed = |local: &str| match run.prefix() {
        b"" => local.as_bytes().to_vec(),
        prefix => [prefix, b":", local.as_bytes()].concat(),
    };
    let mut new = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            let mut br = Elem::new(prefixed("br"));
            let props = run.elems().find(|c| c.local() == b"rPr");
            br.children.extend(props.cloned().map(Node::Elem));
            new.push(Node::Elem(br));
        }
        if !line.is_empty() {
            let mut run = run.clone();
            for child in &mut run.children {
                if let Node::Elem(t) = child {
                    if t.local() == b"t" {
                        t.children = vec![Node::Text(escape(line).into_bytes())];
                    }
                }
            }
            new.push(Node::Elem(run));
        }
    }
    let is_text = |n: &Node| matches!(n, Node::Elem(c) if matches!(c.local(), b"r" | b"br"));
    let at = e.children.iter().position(is_text).unwrap_or(0);
    e.children.retain(|n| !is_text(n));
    e.children.splice(at..at, new);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml_tree::Document;

    fn texts(xml: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut doc = Document::parse(xml.as_bytes(), "x").unwrap();
        each_text(&mut doc.root, &mut |_, text| out.push(text));
        out
    }

    fn replace(xml: &str, new: &str) -> String {
        let mut doc = Document::parse(xml.as_bytes(), "x").unwrap();
        each_text(&mut doc.root, &mut |e, _| set_text(e, new));
        String::from_utf8(doc.to_bytes()).unwrap()
    }

    #[test]
    fn names_but_no_values_or_formulas() {
        let xml = "<c:chartSpace><c:title><c:tx><c:rich><a:p><a:pPr/><a:r><a:t>Costs</a:t></a:r></a:p></c:rich></c:tx></c:title>\
            <c:ser><c:tx><c:strRef><c:f>Sheet1!$B$1</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>North</c:v></c:pt></c:strCache></c:strRef></c:tx>\
            <c:cat><c:multiLvlStrRef><c:f>x</c:f><c:multiLvlStrCache><c:lvl><c:pt><c:v>May</c:v></c:pt></c:lvl></c:multiLvlStrCache></c:multiLvlStrRef></c:cat>\
            <c:val><c:numRef><c:f>y</c:f><c:numCache><c:formatCode>General</c:formatCode><c:pt><c:v>4.3</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser>\
            <c:ser><c:tx><c:v>South</c:v></c:tx></c:ser></c:chartSpace>";
        assert_eq!(texts(xml), ["Costs", "North", "May", "South"]);
        let xml = "<cx:chartSpace><cx:strDim><cx:f>x</cx:f><cx:lvl><cx:pt idx=\"0\">May</cx:pt></cx:lvl></cx:strDim>\
            <cx:numDim><cx:f>y</cx:f><cx:lvl><cx:pt>5</cx:pt></cx:lvl></cx:numDim>\
            <cx:tx><cx:txData><cx:f>z</cx:f><cx:v>North</cx:v></cx:txData></cx:tx></cx:chartSpace>";
        assert_eq!(texts(xml), ["May", "North"]);
        let changed = replace(xml, "A & B");
        assert_eq!(changed.matches("A &amp; B").count(), 2);
        assert!(changed.contains("<cx:f>x</cx:f>") && changed.contains("<cx:pt>5</cx:pt>"));
    }

    #[test]
    fn a_paragraph_keeps_the_format_of_its_longest_run() {
        let p = "<a:p><a:pPr/><a:r><a:rPr b=\"1\"/><a:t>The </a:t></a:r><a:br/><a:r><a:rPr sz=\"9\"/><a:t>costs</a:t></a:r><a:r><a:t>of it</a:t></a:r><a:endParaRPr/></a:p>";
        assert_eq!(texts(p), ["The \ncostsof it"]);
        assert_eq!(
            replace(p, "Eins\nZwei"),
            "<a:p><a:pPr/><a:r><a:rPr sz=\"9\"/><a:t>Eins</a:t></a:r><a:br><a:rPr sz=\"9\"/></a:br><a:r><a:rPr sz=\"9\"/><a:t>Zwei</a:t></a:r><a:endParaRPr/></a:p>"
        );
        // Word fills in the value.
        let p = "<a:p><a:fld type=\"VALUE\"><a:t>[VALUE]</a:t></a:fld><a:r><a:t> euros</a:t></a:r></a:p>";
        assert_eq!(texts(p), [""]);
        assert_eq!(
            replace("<a:p><a:endParaRPr/></a:p>", "x"),
            "<a:p><a:endParaRPr/></a:p>"
        );
    }
}
