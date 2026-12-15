//! Footnote / endnote consistency checks.
//!
//! * **missing** — a `w:footnoteReference` / `w:endnoteReference` whose id
//!   has no note (Word reports the file as damaged) — an *issue*;
//! * **duplicate ids** — two notes with the same id — an *issue*;
//! * **unreferenced** notes, notes referenced more than once, **empty**
//!   notes, and **unmatched inline markers** — `[3]` / `[^3]` left in the
//!   main-story text, typically from a markdown conversion whose notes
//!   were never injected — *warnings*.

use std::collections::BTreeMap;

use crate::error::Result;
use crate::ns::{PART_ENDNOTES, PART_FOOTNOTES, W};
use crate::package::Package;
use crate::steps::paragraph_texts;
use crate::xml_tree::{unescape, Document, Elem, Node};

/// A note by kind and id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct NoteId {
    /// `"footnote"` or `"endnote"`.
    pub kind: &'static str,
    /// The `w:id`.
    pub id: i64,
}

/// An inline `[N]` / `[^N]` marker found in the main story.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineMarker {
    /// The marker as written, e.g. `[3]`.
    pub marker: String,
    /// Main-story paragraph index (as in `paragraphs` / `apply-steps`).
    pub paragraph: usize,
}

/// Cap on the number of inline markers listed (the count is exact).
pub const MAX_LISTED_MARKERS: usize = 200;

/// Result of [`check_notes`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotesCheckReport {
    /// Footnotes defined (separators excluded).
    pub footnotes: usize,
    /// Endnotes defined (separators excluded).
    pub endnotes: usize,
    /// Footnote references in the stories.
    pub footnote_references: usize,
    /// Endnote references in the stories.
    pub endnote_references: usize,
    /// Referenced but not defined (issue).
    pub missing: Vec<NoteId>,
    /// Defined more than once (issue).
    pub duplicate_ids: Vec<NoteId>,
    /// Defined but never referenced (warning).
    pub unreferenced: Vec<NoteId>,
    /// Referenced more than once (warning).
    pub multiply_referenced: Vec<NoteId>,
    /// Defined without any text (warning).
    pub empty: Vec<NoteId>,
    /// Number of inline `[N]` / `[^N]` markers in the main story (warning).
    pub unmatched_marker_count: usize,
    /// The first [`MAX_LISTED_MARKERS`] of them.
    pub unmatched_markers: Vec<InlineMarker>,
}

impl NotesCheckReport {
    /// Problems that make Word repair the file.
    pub fn issue_count(&self) -> usize {
        self.missing.len() + self.duplicate_ids.len()
    }

    /// Human-readable issue lines.
    pub fn issue_lines(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .missing
            .iter()
            .map(|n| format!("{} reference to undefined {} id {}", n.kind, n.kind, n.id))
            .collect();
        v.extend(
            self.duplicate_ids
                .iter()
                .map(|n| format!("{} id {} is defined more than once", n.kind, n.id)),
        );
        v
    }

    /// Human-readable warning lines.
    pub fn warning_lines(&self) -> Vec<String> {
        let mut v = Vec::new();
        for n in &self.unreferenced {
            v.push(format!("{} {} is never referenced", n.kind, n.id));
        }
        for n in &self.multiply_referenced {
            v.push(format!("{} {} is referenced more than once", n.kind, n.id));
        }
        for n in &self.empty {
            v.push(format!("{} {} is empty", n.kind, n.id));
        }
        if self.unmatched_marker_count > 0 {
            let sample: Vec<&str> = self
                .unmatched_markers
                .iter()
                .take(5)
                .map(|m| m.marker.as_str())
                .collect();
            v.push(format!(
                "{} inline note marker(s) left in the text (e.g. {})",
                self.unmatched_marker_count,
                sample.join(", ")
            ));
        }
        v
    }
}

/// Check footnote/endnote consistency of `pkg`.
pub fn check_notes(pkg: &Package) -> Result<NotesCheckReport> {
    let mut r = NotesCheckReport::default();
    // References, from every story part.
    let mut refs: BTreeMap<NoteId, usize> = BTreeMap::new();
    let story_parts: Vec<String> = pkg
        .parts()
        .map(|(n, _)| n)
        .filter(|n| {
            n.strip_prefix("word/")
                .is_some_and(|f| !f.contains('/') && f.ends_with(".xml"))
        })
        .filter(|n| {
            let f = &n[5..];
            f == "document.xml"
                || f == "footnotes.xml"
                || f == "endnotes.xml"
                || f.starts_with("header")
                || f.starts_with("footer")
        })
        .map(str::to_string)
        .collect();
    for part in &story_parts {
        let Some(bytes) = pkg.get_part(part) else {
            continue;
        };
        let doc = Document::parse(bytes, part)?;
        let w = prefix(&doc);
        collect_refs(&doc.root, &w, &mut refs);
    }
    r.footnote_references = refs
        .iter()
        .filter(|(k, _)| k.kind == "footnote")
        .map(|(_, n)| n)
        .sum();
    r.endnote_references = refs
        .iter()
        .filter(|(k, _)| k.kind == "endnote")
        .map(|(_, n)| n)
        .sum();

    // Definitions.
    let mut defs: BTreeMap<NoteId, usize> = BTreeMap::new();
    for (part, kind) in [(PART_FOOTNOTES, "footnote"), (PART_ENDNOTES, "endnote")] {
        let Some(bytes) = pkg.get_part(part) else {
            continue;
        };
        let doc = Document::parse(bytes, part)?;
        let w = prefix(&doc);
        for note in doc
            .root
            .elems()
            .filter(|e| e.name == [&w[..], kind.as_bytes()].concat())
        {
            let ty = note.attr(&[&w[..], b"type"].concat()).map(unescape);
            if ty.as_deref().is_some_and(|t| t != "normal") {
                continue;
            }
            let Some(id) = note
                .attr(&[&w[..], b"id"].concat())
                .and_then(|v| unescape(v).trim().parse::<i64>().ok())
            else {
                continue;
            };
            let key = NoteId { kind, id };
            *defs.entry(key).or_default() += 1;
            if text_of(note, &w).trim().is_empty() && defs[&key] == 1 {
                r.empty.push(key);
            }
        }
    }
    r.footnotes = defs.keys().filter(|k| k.kind == "footnote").count();
    r.endnotes = defs.keys().filter(|k| k.kind == "endnote").count();
    for (k, n) in &defs {
        if *n > 1 {
            r.duplicate_ids.push(*k);
        }
        if !refs.contains_key(k) {
            r.unreferenced.push(*k);
        }
    }
    for (k, n) in &refs {
        if !defs.contains_key(k) {
            r.missing.push(*k);
        } else if *n > 1 {
            r.multiply_referenced.push(*k);
        }
    }

    // Inline markers left in the main story.
    if let Ok(texts) = paragraph_texts(pkg) {
        for (i, t) in texts.iter().enumerate() {
            for m in inline_markers(t) {
                r.unmatched_marker_count += 1;
                if r.unmatched_markers.len() < MAX_LISTED_MARKERS {
                    r.unmatched_markers.push(InlineMarker {
                        marker: m,
                        paragraph: i,
                    });
                }
            }
        }
    }
    Ok(r)
}

fn prefix(doc: &Document) -> Vec<u8> {
    let mut w = doc.prefix_for(W).unwrap_or_else(|| b"w".to_vec());
    w.push(b':');
    w
}

fn collect_refs(e: &Elem, w: &[u8], refs: &mut BTreeMap<NoteId, usize>) {
    for c in e.elems() {
        let kind = match c.name.strip_prefix(w) {
            Some(b"footnoteReference") => Some("footnote"),
            Some(b"endnoteReference") => Some("endnote"),
            _ => None,
        };
        if let Some(kind) = kind {
            if let Some(id) = c
                .attr(&[w, b"id"].concat())
                .and_then(|v| unescape(v).trim().parse::<i64>().ok())
            {
                *refs.entry(NoteId { kind, id }).or_default() += 1;
            }
        }
        collect_refs(c, w, refs);
    }
}

fn text_of(e: &Elem, w: &[u8]) -> String {
    let mut s = String::new();
    for c in &e.children {
        if let Node::Elem(c) = c {
            if c.name.strip_prefix(w) == Some(b"t") {
                s.push_str(&c.text());
            } else {
                s.push_str(&text_of(c, w));
            }
        }
    }
    s
}

/// `[12]` and `[^12]` (1–4 digits) in `text`.
fn inline_markers(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            let mut j = i + 1;
            if chars.get(j) == Some(&'^') {
                j += 1;
            }
            let digits_start = j;
            while chars.get(j).is_some_and(char::is_ascii_digit) {
                j += 1;
            }
            let n = j - digits_start;
            if (1..=4).contains(&n) && chars.get(j) == Some(&']') {
                out.push(chars[i..=j].iter().collect());
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

    fn pkg(body: &str, footnotes: Option<&str>) -> Package {
        let mut p = Package::new();
        p.set_part("[Content_Types].xml", b"<Types/>".to_vec());
        p.set_part(
            "word/document.xml",
            format!(r#"<w:document xmlns:w="{W_NS}"><w:body>{body}</w:body></w:document>"#)
                .into_bytes(),
        );
        if let Some(f) = footnotes {
            p.set_part(
                PART_FOOTNOTES,
                format!(r#"<w:footnotes xmlns:w="{W_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>{f}</w:footnotes>"#)
                    .into_bytes(),
            );
        }
        p
    }

    fn fref(id: i64) -> String {
        format!(r#"<w:r><w:footnoteReference w:id="{id}"/></w:r>"#)
    }

    fn note(id: i64, text: &str) -> String {
        format!(
            r#"<w:footnote w:id="{id}"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t>{text}</w:t></w:r></w:p></w:footnote>"#
        )
    }

    #[test]
    fn consistent_notes_are_clean() {
        let body = format!(
            r#"<w:p><w:r><w:t>Satz.</w:t></w:r>{}{}</w:p>"#,
            fref(1),
            fref(2)
        );
        let notes = format!("{}{}", note(1, "Eins"), note(2, "Zwei"));
        let r = check_notes(&pkg(&body, Some(&notes))).unwrap();
        assert_eq!(r.footnotes, 2);
        assert_eq!(r.footnote_references, 2);
        assert_eq!(r.issue_count(), 0);
        assert!(r.warning_lines().is_empty(), "{:?}", r.warning_lines());
    }

    #[test]
    fn finds_missing_duplicate_unused_multiple_and_empty() {
        let body = format!(
            r#"<w:p><w:r><w:t>Text</w:t></w:r>{}{}{}</w:p>"#,
            fref(1),
            fref(1),
            fref(7)
        );
        let notes = format!(
            "{}{}{}{}",
            note(1, "Eins"),
            note(2, "Zwei"),
            note(2, "Zwei bis"),
            note(3, " ")
        );
        let r = check_notes(&pkg(&body, Some(&notes))).unwrap();
        let id = |id| NoteId {
            kind: "footnote",
            id,
        };
        assert_eq!(r.missing, vec![id(7)]);
        assert_eq!(r.duplicate_ids, vec![id(2)]);
        assert_eq!(r.unreferenced, vec![id(2), id(3)]);
        assert_eq!(r.multiply_referenced, vec![id(1)]);
        assert_eq!(r.empty, vec![id(3)]);
        assert_eq!(r.issue_count(), 2);
        assert_eq!(r.issue_lines().len(), 2);
    }

    #[test]
    fn finds_inline_markers_left_in_text() {
        let body = r#"<w:p><w:r><w:t>Behauptung.[3] Und [^4], aber nicht [12345] oder [a1].</w:t></w:r></w:p><w:p><w:r><w:t>[5]</w:t></w:r></w:p>"#;
        let r = check_notes(&pkg(body, None)).unwrap();
        assert_eq!(r.unmatched_marker_count, 3);
        assert_eq!(
            r.unmatched_markers,
            vec![
                InlineMarker {
                    marker: "[3]".into(),
                    paragraph: 0
                },
                InlineMarker {
                    marker: "[^4]".into(),
                    paragraph: 0
                },
                InlineMarker {
                    marker: "[5]".into(),
                    paragraph: 1
                },
            ]
        );
        assert_eq!(r.issue_count(), 0);
        assert_eq!(r.warning_lines().len(), 1);
    }
}
