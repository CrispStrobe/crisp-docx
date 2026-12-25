//! Which parts belong together in two versions of a document.

use crate::error::Result;
use crate::ns::PART_DOCUMENT;
use crate::package::Package;
use crate::story::{relations, DRAWING_KINDS, STORY_KINDS};

/// The parts with text that are the same in two versions of a document, for example
/// a document and its translation. Word may give headers, footers and charts new
/// names when it saves a document, so what counts is the order in which the text
/// refers to them. If one version has more parts of a kind than the other, those
/// parts are left out.
pub fn matching_parts(a: &Package, b: &Package) -> Result<Vec<(String, String)>> {
    let document = (PART_DOCUMENT.to_string(), PART_DOCUMENT.to_string());
    let mut out = vec![document.clone()];
    for kind in STORY_KINDS {
        add(a, b, &document, kind, &mut out)?;
    }
    for text in out.clone() {
        for kind in DRAWING_KINDS {
            let first = out.len();
            add(a, b, &text, kind, &mut out)?;
            let drawings = out[first..].to_vec();
            for drawing in drawings {
                add(a, b, &drawing, "chartUserShapes", &mut out)?;
            }
        }
    }
    Ok(out)
}

fn add(
    a: &Package,
    b: &Package,
    parents: &(String, String),
    kind: &str,
    out: &mut Vec<(String, String)>,
) -> Result<()> {
    let of_a = in_order(a, &parents.0, kind)?;
    let of_b = in_order(b, &parents.1, kind)?;
    if of_a.len() == of_b.len() {
        out.extend(of_a.into_iter().zip(of_b));
    }
    Ok(())
}

/// The related parts of `part` in the order in which it refers to them.
fn in_order(pkg: &Package, part: &str, kind: &str) -> Result<Vec<String>> {
    let text = pkg.get_part(part).unwrap_or_default();
    let mut found: Vec<(usize, String)> = Vec::new();
    for (id, target) in relations(pkg, part, &[kind])? {
        let id = format!("\"{id}\"").into_bytes();
        let at = text.windows(id.len()).position(|w| w == id);
        found.push((at.unwrap_or(usize::MAX), target));
    }
    found.sort();
    let mut out: Vec<String> = Vec::new();
    for (_, target) in found {
        if !out.contains(&target) {
            out.push(target);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(text: &str, rels: &[(&str, &str, &str)]) -> Package {
        let mut pkg = Package::new();
        let mut all = String::new();
        for (id, kind, target) in rels {
            all +=
                &format!(r#"<Relationship Id="{id}" Type="http://x/{kind}" Target="{target}"/>"#);
            pkg.set_part(format!("word/{target}"), Vec::new());
        }
        let all = format!("<Relationships>{all}</Relationships>");
        pkg.set_part("word/_rels/document.xml.rels", all.into_bytes());
        pkg.set_part(PART_DOCUMENT, text.as_bytes().to_vec());
        pkg
    }

    #[test]
    fn renamed_parts_are_found_by_their_place_in_the_text() {
        let a = package(
            r#"<a id="rId1"/><a id="rId2"/><a id="rId10"/>"#,
            &[
                ("rId1", "header", "header1.xml"),
                ("rId2", "header", "header2.xml"),
                ("rId10", "chart", "charts/chart7.xml"),
                ("rId4", "footnotes", "footnotes.xml"),
                ("rId5", "footer", "footer1.xml"),
            ],
        );
        let b = package(
            r#"<a id="rId3"/><a id="rId1"/><a id="rId2"/>"#,
            &[
                ("rId1", "header", "header1.xml"),
                ("rId2", "chart", "charts/chart1.xml"),
                ("rId3", "header", "header2.xml"),
                ("rId4", "footnotes", "footnotes.xml"),
            ],
        );
        let pairs = matching_parts(&a, &b).unwrap();
        let pairs: Vec<(&str, &str)> = pairs.iter().map(|(a, b)| (&**a, &**b)).collect();
        assert_eq!(
            pairs,
            [
                ("word/document.xml", "word/document.xml"),
                ("word/footnotes.xml", "word/footnotes.xml"),
                ("word/header1.xml", "word/header2.xml"),
                ("word/header2.xml", "word/header1.xml"),
                ("word/charts/chart7.xml", "word/charts/chart1.xml"),
            ]
        );
    }
}
