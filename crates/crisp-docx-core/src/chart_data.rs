//! The workbooks behind charts.
//!
//! A chart shows copies of the cells with the names of its series and categories.
//! When someone edits the data in Word, the copies are made again. After a
//! translation of the copies the cells need the same text.

use std::collections::{HashMap, HashSet};

use crate::drawing;
use crate::error::Result;
use crate::package::Package;
use crate::story::{related_parts, Story};
use crate::xml_tree::{escape, unescape, Document, Elem, Node};

/// Give the cells behind charts the names that the charts have now, where these
/// differ from those in `before`. Workbooks with formulas that may depend on the
/// names, and files in other formats than `.xlsx`, stay as they are.
pub fn update_chart_data(pkg: &mut Package, before: &Package) -> Result<()> {
    let mut charts: Vec<String> = Vec::new();
    for part in Story::parts(pkg)? {
        charts.extend(Story::drawing_parts(pkg, &part)?);
    }
    charts.sort();
    charts.dedup();
    for chart in charts {
        let new: HashMap<String, String> = names(before, &chart)?
            .into_iter()
            .zip(names(pkg, &chart)?)
            .filter(|(old, new)| old != new && !old.trim().is_empty())
            .collect();
        if new.is_empty() {
            continue;
        }
        for workbook in related_parts(pkg, &chart, &["package"])? {
            let bytes = pkg.get_part(&workbook).unwrap_or_default();
            if let Some(bytes) = rename_cells(bytes, &new) {
                pkg.set_part(workbook, bytes);
            }
        }
    }
    Ok(())
}

/// The names of series and categories, without titles.
fn names(pkg: &Package, chart: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    if let Some(bytes) = pkg.get_part(chart) {
        let mut doc = Document::parse(bytes, chart)?;
        drawing::each_text(&mut doc.root, &mut |e, text| {
            if e.local() != b"p" {
                out.push(text);
            }
        });
    }
    Ok(out)
}

/// The workbook with new texts, or `None` if it stays as it is.
fn rename_cells(workbook: &[u8], new: &HashMap<String, String>) -> Option<Vec<u8>> {
    let mut pkg = Package::from_bytes(workbook).ok()?;
    let parts: Vec<String> = pkg.parts().map(|(name, _)| name.to_string()).collect();
    if parts.iter().any(|name| name.starts_with("xl/pivot")) {
        return None;
    }
    let mut changed = false;
    for part in parts {
        let is_text = part == "xl/sharedStrings.xml"
            || part.starts_with("xl/worksheets/") && part.ends_with(".xml")
            || part.starts_with("xl/tables/") && part.ends_with(".xml");
        if !is_text {
            continue;
        }
        let mut doc = Document::parse(pkg.get_part(&part)?, &part).ok()?;
        if has_dependent_formula(&doc.root) {
            return None;
        }
        if rename(&mut doc.root, new) {
            // Excel repairs a table with two columns of the same name.
            let mut columns = HashSet::new();
            if !each_column(&doc.root, &mut |name| columns.insert(name.to_lowercase())) {
                return None;
            }
            pkg.set_part(&part, doc.to_bytes());
            changed = true;
        }
    }
    changed.then(|| pkg.to_bytes().ok())?
}

/// Whether a formula has a text or the name of a table column in it.
fn has_dependent_formula(e: &Elem) -> bool {
    let is_formula = matches!(
        e.local(),
        b"f" | b"calculatedColumnFormula" | b"totalsRowFormula"
    );
    (is_formula && e.text().contains(['"', '[']))
        || matches!(e.local(), b"formula1" | b"formula2") && e.text().contains('"')
        || e.elems().any(has_dependent_formula)
}

fn rename(e: &mut Elem, new: &HashMap<String, String>) -> bool {
    match e.local() {
        // A text, perhaps in runs with formatting.
        b"si" | b"is" => {
            let mut text = String::new();
            for t in e.elems() {
                match t.local() {
                    b"t" => text.push_str(&t.text()),
                    b"r" => text.extend(t.elems().filter(|t| t.local() == b"t").map(Elem::text)),
                    _ => {}
                }
            }
            let Some(new) = new.get(&text) else {
                return false;
            };
            let mut t = Elem::new(match e.prefix() {
                b"" => b"t".to_vec(),
                prefix => [prefix, b":t"].concat(),
            });
            t.set_attr(b"xml:space", "preserve");
            t.children = vec![Node::Text(escape(new).into_bytes())];
            e.children = vec![Node::Elem(t)];
            true
        }
        b"tableColumn" => rename_attr(e, b"name", new),
        b"filter" => rename_attr(e, b"val", new),
        _ => {
            let mut changed = false;
            for child in &mut e.children {
                if let Node::Elem(child) = child {
                    changed |= rename(child, new);
                }
            }
            changed
        }
    }
}

fn rename_attr(e: &mut Elem, attr: &[u8], new: &HashMap<String, String>) -> bool {
    const BREAK: &str = "_x000a_";
    let old = unescape(e.attr(attr).unwrap_or_default());
    let text = old.replace(BREAK, "\n").replace("_x000A_", "\n");
    match new.get(&text) {
        Some(new) => {
            e.set_attr(attr, &new.replace('\n', BREAK));
            true
        }
        None => false,
    }
}

/// Whether `check` holds for the names of all columns.
fn each_column(e: &Elem, check: &mut impl FnMut(String) -> bool) -> bool {
    if e.local() == b"tableColumn" {
        return check(unescape(e.attr(b"name").unwrap_or_default()));
    }
    e.elems().all(|child| each_column(child, check))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ns::PART_DOCUMENT;

    const STRINGS: &str = "xl/sharedStrings.xml";
    const TABLE: &str = "xl/tables/table1.xml";

    fn workbook(sheet: &str, columns: [&str; 2]) -> Vec<u8> {
        let mut pkg = Package::new();
        let [a, b] = columns;
        let table = format!(
            r#"<table><autoFilter><filter val="North"/></autoFilter><tableColumns><tableColumn name="{a}"/><tableColumn name="{b}"/></tableColumns></table>"#
        );
        for (part, xml) in [
            ("[Content_Types].xml", "<Types/>"),
            (
                STRINGS,
                "<sst><si><t>North</t></si><si><r><rPr/><t>So</t></r><r><t>uth</t></r><rPh><t>x</t></rPh></si><si><t>Other</t></si></sst>",
            ),
            ("xl/worksheets/sheet1.xml", sheet),
            (TABLE, &table),
        ] {
            pkg.set_part(part, xml.as_bytes().to_vec());
        }
        pkg.to_bytes().unwrap()
    }

    fn names(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        let owned = |(a, b): &(&str, &str)| (a.to_string(), b.to_string());
        pairs.iter().map(owned).collect()
    }

    fn part(workbook: &[u8], name: &str) -> String {
        let pkg = Package::from_bytes(workbook).unwrap();
        String::from_utf8(pkg.get_part(name).unwrap().to_vec()).unwrap()
    }

    const SHEET: &str = r#"<worksheet><c t="inlineStr"><is><t>North</t></is></c><c><f>SUM(A1:A2)</f><v>1</v></c></worksheet>"#;

    #[test]
    fn cells_and_columns_get_the_new_names() {
        let new = names(&[
            ("North", "Nord & Ost"),
            ("South", "Süden"),
            ("a\nb", "c\nd"),
        ]);
        let out = rename_cells(&workbook(SHEET, ["North", "a_x000a_b"]), &new).unwrap();
        assert_eq!(
            part(&out, STRINGS),
            r#"<sst><si><t xml:space="preserve">Nord &amp; Ost</t></si><si><t xml:space="preserve">Süden</t></si><si><t>Other</t></si></sst>"#
        );
        let table = part(&out, TABLE);
        assert!(table.contains(r#"<filter val="Nord &amp; Ost"/>"#));
        assert!(table.contains(r#"name="Nord &amp; Ost"/><tableColumn name="c_x000a_d""#));
        assert!(part(&out, "xl/worksheets/sheet1.xml").contains("Nord &amp; Ost"));
    }

    #[test]
    fn workbooks_that_could_break_stay() {
        let new = names(&[("North", "Same"), ("South", "same")]);
        assert!(rename_cells(&workbook(SHEET, ["North", "South"]), &new).is_none());
        for formula in ["IF(A1=\"North\",1,2)", "SUM(Table1[North])"] {
            let sheet = format!("<worksheet><c><f>{formula}</f></c></worksheet>");
            let formula = rename_cells(&workbook(&sheet, ["a", "b"]), &names(&[("North", "x")]));
            assert!(formula.is_none());
        }
        let other = names(&[("West", "x")]);
        assert!(rename_cells(&workbook(SHEET, ["a", "b"]), &other).is_none());
        assert!(rename_cells(b"no zip", &new).is_none());
    }

    #[test]
    fn from_the_chart_to_the_workbook() {
        let chart = |name: &str| {
            format!("<c:chartSpace><c:title><a:p><a:r><a:t>Other</a:t></a:r></a:p></c:title><c:tx><c:v>{name}</c:v></c:tx></c:chartSpace>")
        };
        let rel = |kind: &str, target: &str| {
            format!(
                r#"<Relationships><Relationship Type="http://x/{kind}" Target="{target}"/></Relationships>"#
            )
        };
        let mut before = Package::new();
        for (part, xml) in [
            (PART_DOCUMENT, "<w:document/>".into()),
            (
                "word/_rels/document.xml.rels",
                rel("chart", "charts/chart1.xml"),
            ),
            ("word/charts/chart1.xml", chart("North")),
            (
                "word/charts/_rels/chart1.xml.rels",
                rel("package", "../embeddings/a.xlsx"),
            ),
        ] {
            before.set_part(part, xml.into_bytes());
        }
        before.set_part("word/embeddings/a.xlsx", workbook(SHEET, ["North", "x"]));
        let mut after = before.clone();
        update_chart_data(&mut after, &before).unwrap();
        let same = |a: &Package| a.get_part("word/embeddings/a.xlsx").unwrap().to_vec();
        assert_eq!(same(&after), same(&before));
        after.set_part("word/charts/chart1.xml", chart("Nord").into_bytes());
        update_chart_data(&mut after, &before).unwrap();
        let strings = part(&same(&after), STRINGS);
        assert!(strings.contains("Nord<") && strings.contains("Other"));
    }
}
