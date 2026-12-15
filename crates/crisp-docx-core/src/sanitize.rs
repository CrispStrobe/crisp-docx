//! Remove comments, tracked changes, personal metadata and rsids before a
//! document leaves the house.
//!
//! * **comments** — `w:commentRangeStart` / `w:commentRangeEnd` /
//!   `w:commentReference` anchors in every story, plus the comments parts
//!   (`comments.xml`, `commentsExtended.xml`, `commentsIds.xml`,
//!   `commentsExtensible.xml`) with their relationships and content types.
//! * **revisions** — accept or reject every tracked change: `w:ins`,
//!   `w:del`, `w:moveFrom`, `w:moveTo` (with their range markers), property
//!   changes (`w:rPrChange`, `w:pPrChange`, `w:sectPrChange`,
//!   `w:tblPrChange`, `w:tblPrExChange`, `w:trPrChange`, `w:tcPrChange`,
//!   `w:tblGridChange`, `w:numberingChange`), inserted/deleted paragraph
//!   marks (paragraphs are merged as Word does) and inserted/deleted table
//!   rows. Rejected property changes restore the recorded original
//!   properties in schema order. `w:trackRevisions` is switched off.
//! * **metadata** — `dc:creator`, `cp:lastModifiedBy` (core properties),
//!   `Company`, `Manager`, `Template` (app properties), the attached
//!   template path in `settings.xml`, and `people.xml` (author list).
//! * **rsids** — the [`crate::strip_rsids`] pass.

use crate::error::Result;
use crate::ns::{PART_CONTENT_TYPES, PART_DOCUMENT_RELS, W};
use crate::package::Package;
use crate::rsid_strip::strip_rsids;
use crate::xml_tree::{unescape, Document, Elem, Node};

/// What to do with tracked changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevisionMode {
    /// Keep insertions, drop deletions — the document as it currently reads.
    Accept,
    /// Drop insertions, restore deletions — the document before the edits.
    Reject,
}

/// Which sanitisation passes to run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SanitizeOptions {
    /// Remove comments and their anchors.
    pub comments: bool,
    /// Accept or reject all tracked changes.
    pub revisions: Option<RevisionMode>,
    /// Remove personal / organisational metadata.
    pub metadata: bool,
    /// Strip rsid / paraId tracking attributes.
    pub rsids: bool,
}

/// What [`sanitize`] removed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SanitizeReport {
    /// `w:comment` entries removed with the comments part.
    pub comments_removed: usize,
    /// Comment anchors (range start/end, reference) removed from stories.
    pub comment_anchors_removed: usize,
    /// `w:ins` regions resolved.
    pub insertions: usize,
    /// `w:del` regions resolved.
    pub deletions: usize,
    /// `w:moveFrom` / `w:moveTo` regions resolved.
    pub moves: usize,
    /// Property changes resolved (`w:rPrChange`, `w:pPrChange`, …).
    pub property_changes: usize,
    /// Paragraph-mark revisions resolved.
    pub paragraph_marks: usize,
    /// Paragraphs merged because their mark was removed.
    pub paragraphs_merged: usize,
    /// Table rows removed (deleted rows accepted / inserted rows rejected).
    pub rows_removed: usize,
    /// Metadata fields removed (`creator`, `lastModifiedBy`, `Company`,
    /// `Manager`, `Template`, `attachedTemplate`).
    pub metadata_removed: Vec<String>,
    /// rsid / paraId attributes removed.
    pub rsid_attrs_removed: usize,
    /// Parts removed from the package.
    pub parts_removed: Vec<String>,
    /// Whether `w:trackRevisions` was switched off in `settings.xml`.
    pub track_revisions_disabled: bool,
}

const REL_SUFFIX_COMMENTS: &[&str] = &[
    "/comments",
    "/commentsExtended",
    "/commentsIds",
    "/commentsExtensible",
];
const REL_SUFFIX_PEOPLE: &[&str] = &["/people"];
const PART_SETTINGS: &str = "word/settings.xml";
const PART_SETTINGS_RELS: &str = "word/_rels/settings.xml.rels";
const PART_CORE: &str = "docProps/core.xml";
const PART_APP: &str = "docProps/app.xml";

/// Run the selected passes. Parts that need no change stay byte-identical.
pub fn sanitize(pkg: &mut Package, opts: &SanitizeOptions) -> Result<SanitizeReport> {
    let mut report = SanitizeReport::default();
    if opts.comments {
        remove_comments(pkg, &mut report)?;
    }
    if let Some(mode) = opts.revisions {
        resolve_revisions(pkg, mode, &mut report)?;
    }
    if opts.metadata {
        remove_metadata(pkg, &mut report)?;
    }
    if opts.rsids {
        report.rsid_attrs_removed = strip_rsids(pkg)?;
    }
    Ok(report)
}

// ---------------------------------------------------------------------------
// helpers

fn w_prefix(doc: &Document) -> Vec<u8> {
    let mut w = doc.prefix_for(W).unwrap_or_else(|| b"w".to_vec());
    w.push(b':');
    w
}

fn wlocal<'a>(e: &'a Elem, w: &[u8]) -> Option<&'a [u8]> {
    e.name.strip_prefix(w)
}

fn is_w(e: &Elem, w: &[u8], local: &str) -> bool {
    wlocal(e, w) == Some(local.as_bytes())
}

/// Every part that holds story content (body, notes, headers, footers,
/// comments).
fn story_parts(pkg: &Package) -> Vec<String> {
    pkg.parts()
        .map(|(n, _)| n)
        .filter(|n| {
            let Some(file) = n.strip_prefix("word/") else {
                return false;
            };
            !file.contains('/')
                && file.ends_with(".xml")
                && (file == "document.xml"
                    || file == "footnotes.xml"
                    || file == "endnotes.xml"
                    || file == "comments.xml"
                    || file.starts_with("header")
                    || file.starts_with("footer"))
        })
        .map(str::to_string)
        .collect()
}

/// Resolve a relationship target against the directory of its source part.
fn resolve_target(base_dir: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return abs.to_string();
    }
    let mut parts: Vec<&str> = base_dir.split('/').filter(|s| !s.is_empty()).collect();
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// Remove relationships (and the parts they point to) whose type ends in
/// one of `suffixes`. Returns the removed part names.
fn remove_related_parts(
    pkg: &mut Package,
    rels_part: &str,
    base_dir: &str,
    suffixes: &[&str],
) -> Result<Vec<String>> {
    let Some(bytes) = pkg.get_part(rels_part) else {
        return Ok(Vec::new());
    };
    let mut rels = Document::parse(bytes, rels_part)?;
    let mut targets = Vec::new();
    rels.root.children.retain(|n| {
        let Node::Elem(e) = n else { return true };
        let ty = e.attr(b"Type").map(unescape).unwrap_or_default();
        let external = e.attr(b"TargetMode").is_some_and(|m| m == b"External");
        if suffixes.iter().any(|s| ty.ends_with(s)) {
            if !external {
                if let Some(t) = e.attr(b"Target") {
                    targets.push(resolve_target(base_dir, &unescape(t)));
                }
            }
            return false;
        }
        true
    });
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    pkg.set_part(rels_part, rels.to_bytes());
    let mut removed = Vec::new();
    for part in targets {
        if pkg.remove_part(&part) {
            removed.push(part.clone());
        }
        let (dir, file) = part.rsplit_once('/').unwrap_or(("", part.as_str()));
        let own_rels = if dir.is_empty() {
            format!("_rels/{file}.rels")
        } else {
            format!("{dir}/_rels/{file}.rels")
        };
        if pkg.remove_part(&own_rels) {
            removed.push(own_rels);
        }
        remove_override(pkg, &part)?;
    }
    Ok(removed)
}

fn remove_override(pkg: &mut Package, part: &str) -> Result<()> {
    let Some(bytes) = pkg.get_part(PART_CONTENT_TYPES) else {
        return Ok(());
    };
    let mut ct = Document::parse(bytes, PART_CONTENT_TYPES)?;
    let name = format!("/{part}");
    let before = ct.root.children.len();
    ct.root.children.retain(|n| match n {
        Node::Elem(e) => {
            !(e.local() == b"Override"
                && e.attr(b"PartName")
                    .is_some_and(|p| unescape(p).eq_ignore_ascii_case(&name)))
        }
        _ => true,
    });
    if ct.root.children.len() != before {
        pkg.set_part(PART_CONTENT_TYPES, ct.to_bytes());
    }
    Ok(())
}

/// Parse, edit, and write back a part only if `edit` reports a change.
fn edit_part(
    pkg: &mut Package,
    part: &str,
    edit: impl FnOnce(&mut Document, &[u8]) -> bool,
) -> Result<bool> {
    let Some(bytes) = pkg.get_part(part) else {
        return Ok(false);
    };
    let mut doc = Document::parse(bytes, part)?;
    let w = w_prefix(&doc);
    let changed = edit(&mut doc, &w);
    if changed {
        pkg.set_part(part, doc.to_bytes());
    }
    Ok(changed)
}

// ---------------------------------------------------------------------------
// comments

fn remove_comments(pkg: &mut Package, report: &mut SanitizeReport) -> Result<()> {
    if let Some(bytes) = pkg.get_part("word/comments.xml") {
        let doc = Document::parse(bytes, "word/comments.xml")?;
        let w = w_prefix(&doc);
        report.comments_removed = doc.root.elems().filter(|e| is_w(e, &w, "comment")).count();
    }
    for part in story_parts(pkg) {
        if part == "word/comments.xml" {
            continue;
        }
        let mut n = 0;
        edit_part(pkg, &part, |doc, w| {
            strip_comment_anchors(&mut doc.root, w, &mut n);
            n > 0
        })?;
        report.comment_anchors_removed += n;
    }
    let removed = remove_related_parts(pkg, PART_DOCUMENT_RELS, "word", REL_SUFFIX_COMMENTS)?;
    report.parts_removed.extend(removed);
    Ok(())
}

fn strip_comment_anchors(e: &mut Elem, w: &[u8], n: &mut usize) {
    const ANCHORS: &[&str] = &["commentRangeStart", "commentRangeEnd", "commentReference"];
    let before = e.children.len();
    e.children.retain(|c| match c {
        Node::Elem(c) => !ANCHORS.iter().any(|a| is_w(c, w, a)),
        _ => true,
    });
    *n += before - e.children.len();
    for c in &mut e.children {
        if let Node::Elem(c) = c {
            let had_reference =
                is_w(c, w, "r") && c.elems().any(|x| is_w(x, w, "commentReference"));
            strip_comment_anchors(c, w, n);
            if had_reference {
                // Mark runs that are now empty (only rPr left) for removal.
                if c.elems().all(|x| is_w(x, w, "rPr")) {
                    c.name = b"__drop__".to_vec();
                }
            }
        }
    }
    e.children
        .retain(|c| !matches!(c, Node::Elem(c) if c.name == b"__drop__"));
}

// ---------------------------------------------------------------------------
// revisions

const CHANGE_ELEMENTS: &[&str] = &[
    "rPrChange",
    "pPrChange",
    "sectPrChange",
    "tblPrChange",
    "tblPrExChange",
    "trPrChange",
    "tcPrChange",
    "tblGridChange",
    "numberingChange",
];

/// Range markers and cell markers that simply go away.
const DROP_MARKERS: &[&str] = &[
    "moveFromRangeStart",
    "moveFromRangeEnd",
    "moveToRangeStart",
    "moveToRangeEnd",
    "customXmlInsRangeStart",
    "customXmlInsRangeEnd",
    "customXmlDelRangeStart",
    "customXmlDelRangeEnd",
    "customXmlMoveFromRangeStart",
    "customXmlMoveFromRangeEnd",
    "customXmlMoveToRangeStart",
    "customXmlMoveToRangeEnd",
    "cellIns",
    "cellDel",
];

fn resolve_revisions(
    pkg: &mut Package,
    mode: RevisionMode,
    report: &mut SanitizeReport,
) -> Result<()> {
    let mut parts = story_parts(pkg);
    parts.extend([
        "word/styles.xml".to_string(),
        "word/numbering.xml".to_string(),
    ]);
    for part in parts {
        let mut local = SanitizeReport::default();
        edit_part(pkg, &part, |doc, w| {
            revise(&mut doc.root, w, mode, &mut local);
            local != SanitizeReport::default()
        })?;
        report.insertions += local.insertions;
        report.deletions += local.deletions;
        report.moves += local.moves;
        report.property_changes += local.property_changes;
        report.paragraph_marks += local.paragraph_marks;
        report.paragraphs_merged += local.paragraphs_merged;
        report.rows_removed += local.rows_removed;
    }
    report.track_revisions_disabled = edit_part(pkg, PART_SETTINGS, |doc, w| {
        let before = doc.root.children.len();
        doc.root.children.retain(|c| match c {
            Node::Elem(c) => !is_w(c, w, "trackRevisions"),
            _ => true,
        });
        doc.root.children.len() != before
    })?;
    Ok(())
}

/// The paragraph-mark revision marker of a paragraph, if any.
fn paragraph_mark(p: &Elem, w: &[u8]) -> Option<Vec<u8>> {
    let rpr = p
        .child(&[w, b"pPr"].concat())?
        .child(&[w, b"rPr"].concat())?;
    rpr.elems().find_map(|e| match wlocal(e, w) {
        Some(l @ (b"ins" | b"del" | b"moveFrom" | b"moveTo")) => Some(l.to_vec()),
        _ => None,
    })
}

/// Whether a row disappears: deleted rows on accept, inserted rows on reject.
fn row_removed(tr: &Elem, w: &[u8], mode: RevisionMode) -> bool {
    let Some(trpr) = tr.child(&[w, b"trPr"].concat()) else {
        return false;
    };
    let want = match mode {
        RevisionMode::Accept => "del",
        RevisionMode::Reject => "ins",
    };
    trpr.elems().any(|e| is_w(e, w, want))
}

fn rename_deleted_text(e: &mut Elem, w: &[u8]) {
    if is_w(e, w, "delText") {
        e.name = [w, b"t"].concat();
    } else if is_w(e, w, "delInstrText") {
        e.name = [w, b"instrText"].concat();
    }
    for c in &mut e.children {
        if let Node::Elem(c) = c {
            rename_deleted_text(c, w);
        }
    }
}

fn revise(e: &mut Elem, w: &[u8], mode: RevisionMode, rep: &mut SanitizeReport) {
    let parent = wlocal(e, w).map(<[u8]>::to_vec).unwrap_or_default();
    let old = std::mem::take(&mut e.children);
    let mut out: Vec<Node> = Vec::with_capacity(old.len());
    // Parallel to `out`: paragraphs whose mark is removed (merge forward).
    let mut merge: Vec<bool> = Vec::with_capacity(old.len());
    for node in old {
        let Node::Elem(mut c) = node else {
            out.push(node);
            merge.push(false);
            continue;
        };
        let l = wlocal(&c, w).map(<[u8]>::to_vec);
        let l = l.as_deref();
        let is_marker_parent = matches!(parent.as_slice(), b"rPr" | b"numPr" | b"trPr");
        match l {
            Some(b"ins" | b"del" | b"moveFrom" | b"moveTo") if is_marker_parent => {
                if parent == b"rPr" {
                    rep.paragraph_marks += 1;
                } else if parent == b"numPr" {
                    rep.property_changes += 1;
                }
                // Row markers are counted where the row is handled.
                continue;
            }
            Some(m) if DROP_MARKERS.iter().any(|d| d.as_bytes() == m) => continue,
            Some(b"ins" | b"moveTo") => {
                if l == Some(b"ins") {
                    rep.insertions += 1;
                } else {
                    rep.moves += 1;
                }
                if mode == RevisionMode::Accept {
                    revise(&mut c, w, mode, rep);
                    for n in c.children {
                        out.push(n);
                        merge.push(false);
                    }
                }
                continue;
            }
            Some(b"del" | b"moveFrom") => {
                if l == Some(b"del") {
                    rep.deletions += 1;
                } else {
                    rep.moves += 1;
                }
                if mode == RevisionMode::Reject {
                    revise(&mut c, w, mode, rep);
                    rename_deleted_text(&mut c, w);
                    for n in c.children {
                        out.push(n);
                        merge.push(false);
                    }
                }
                continue;
            }
            Some(m) if CHANGE_ELEMENTS.iter().any(|d| d.as_bytes() == m) => {
                rep.property_changes += 1;
                if mode == RevisionMode::Reject && m != b"numberingChange" {
                    out.push(Node::Elem(c));
                    merge.push(false);
                }
                continue;
            }
            Some(b"tr") if row_removed(&c, w, mode) => {
                rep.rows_removed += 1;
                continue;
            }
            _ => {}
        }
        let removes_mark = l == Some(b"p")
            && paragraph_mark(&c, w).is_some_and(|m| match mode {
                RevisionMode::Accept => m == b"del" || m == b"moveFrom",
                RevisionMode::Reject => m == b"ins" || m == b"moveTo",
            });
        revise(&mut c, w, mode, rep);
        out.push(Node::Elem(c));
        merge.push(removes_mark);
    }
    if mode == RevisionMode::Reject {
        restore_original_properties(&parent, &mut out, w);
    }
    e.children = merge_paragraphs(out, merge, w, rep);
}

/// Reject a property change: replace the current properties with the
/// original ones recorded inside the `*Change` element, keeping the
/// children the original cannot hold, in schema order.
fn restore_original_properties(parent: &[u8], out: &mut Vec<Node>, w: &[u8]) {
    let Some(idx) = out.iter().position(|n| {
        matches!(n, Node::Elem(e) if wlocal(e, w).is_some_and(|l| CHANGE_ELEMENTS.iter().any(|c| c.as_bytes() == l)))
    }) else {
        return;
    };
    let Node::Elem(change) = out.remove(idx) else {
        return;
    };
    // The original properties are the change element's single element child.
    let original: Vec<Node> = change
        .children
        .into_iter()
        .find_map(|n| match n {
            Node::Elem(e) => Some(e.children),
            _ => None,
        })
        .unwrap_or_default();
    let keep = |names: &[&str], out: &[Node]| -> Vec<Node> {
        out.iter()
            .filter(|n| matches!(n, Node::Elem(e) if names.iter().any(|k| is_w(e, w, k))))
            .cloned()
            .collect()
    };
    let new: Vec<Node> = match parent {
        // CT_ParaRPr: ins/del/moveFrom/moveTo markers come first.
        b"rPr" => {
            let mut v = keep(&["ins", "del", "moveFrom", "moveTo"], out);
            v.extend(original);
            v
        }
        // CT_PPr: base properties, then rPr, sectPr.
        b"pPr" => {
            let mut v = original;
            v.extend(keep(&["rPr", "sectPr"], out));
            v
        }
        // CT_SectPr: header/footer references first.
        b"sectPr" => {
            let mut v = keep(&["headerReference", "footerReference"], out);
            v.extend(original);
            v
        }
        // CT_TrPr: base, then ins/del.
        b"trPr" => {
            let mut v = original;
            v.extend(keep(&["ins", "del"], out));
            v
        }
        // CT_TcPr: base, then cell merge markers.
        b"tcPr" => {
            let mut v = original;
            v.extend(keep(&["cellIns", "cellDel", "cellMerge"], out));
            v
        }
        _ => original,
    };
    *out = new;
}

/// Merge each flagged paragraph into the following sibling paragraph
/// (the surviving mark keeps its properties). A flagged paragraph without
/// a following paragraph, or one that ends a section, is kept as is.
fn merge_paragraphs(
    nodes: Vec<Node>,
    merge: Vec<bool>,
    w: &[u8],
    rep: &mut SanitizeReport,
) -> Vec<Node> {
    let is_p = |n: &Node| matches!(n, Node::Elem(e) if is_w(e, w, "p"));
    // For each index: is the next element sibling a paragraph?
    let mut next_is_p = vec![false; nodes.len()];
    let mut seen_p = false;
    for i in (0..nodes.len()).rev() {
        next_is_p[i] = seen_p;
        if let Node::Elem(_) = &nodes[i] {
            seen_p = is_p(&nodes[i]);
        }
    }
    let mut out = Vec::with_capacity(nodes.len());
    let mut carry: Vec<Node> = Vec::new();
    for (i, node) in nodes.into_iter().enumerate() {
        let Node::Elem(mut p) = node else {
            out.push(node);
            continue;
        };
        if !is_w(&p, w, "p") {
            out.push(Node::Elem(p));
            continue;
        }
        if !carry.is_empty() {
            let at = p
                .children
                .iter()
                .position(|n| matches!(n, Node::Elem(e) if is_w(e, w, "pPr")))
                .map_or(0, |i| i + 1);
            let tail = p.children.split_off(at);
            p.children.append(&mut carry);
            p.children.extend(tail);
            p.self_closing = false;
        }
        let ends_section = p
            .child(&[w, b"pPr"].concat())
            .is_some_and(|ppr| ppr.child(&[w, b"sectPr"].concat()).is_some());
        if merge[i] && next_is_p[i] && !ends_section {
            carry = p
                .children
                .into_iter()
                .filter(|n| !matches!(n, Node::Elem(e) if is_w(e, w, "pPr")))
                .collect();
            rep.paragraphs_merged += 1;
            continue;
        }
        out.push(Node::Elem(p));
    }
    out
}

// ---------------------------------------------------------------------------
// metadata

fn remove_metadata(pkg: &mut Package, report: &mut SanitizeReport) -> Result<()> {
    for (part, fields) in [
        (PART_CORE, &["creator", "lastModifiedBy"][..]),
        (PART_APP, &["Company", "Manager", "Template"][..]),
    ] {
        let mut removed = Vec::new();
        edit_part(pkg, part, |doc, _| {
            doc.root.children.retain(|n| match n {
                Node::Elem(e) => {
                    let hit = fields.iter().any(|f| e.local() == f.as_bytes());
                    if hit {
                        removed.push(String::from_utf8_lossy(e.local()).into_owned());
                    }
                    !hit
                }
                _ => true,
            });
            !removed.is_empty()
        })?;
        report.metadata_removed.extend(removed);
    }
    // settings.xml: <w:attachedTemplate r:id="…"/> points at a local path.
    let mut template_rel: Option<String> = None;
    let had_template = edit_part(pkg, PART_SETTINGS, |doc, w| {
        let before = doc.root.children.len();
        doc.root.children.retain(|n| match n {
            Node::Elem(e) if is_w(e, w, "attachedTemplate") => {
                template_rel = e
                    .attrs
                    .iter()
                    .find(|(k, _)| k.ends_with(b":id"))
                    .map(|(_, v)| unescape(v));
                false
            }
            _ => true,
        });
        doc.root.children.len() != before
    })?;
    if had_template {
        report.metadata_removed.push("attachedTemplate".into());
        if let Some(id) = template_rel {
            edit_part(pkg, PART_SETTINGS_RELS, |doc, _| {
                let before = doc.root.children.len();
                doc.root.children.retain(|n| match n {
                    Node::Elem(e) => e.attr(b"Id").map(unescape).as_deref() != Some(id.as_str()),
                    _ => true,
                });
                doc.root.children.len() != before
            })?;
        }
    }
    let removed = remove_related_parts(pkg, PART_DOCUMENT_RELS, "word", REL_SUFFIX_PEOPLE)?;
    report.parts_removed.extend(removed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::check_package;
    use crate::ns::PART_DOCUMENT;

    const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

    fn package(body: &str) -> Package {
        let mut p = Package::new();
        p.set_part(
            PART_CONTENT_TYPES,
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/comments.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/><Override PartName="/word/people.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.people+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/></Types>"#.to_vec(),
        );
        p.set_part(
            "_rels/.rels",
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>"#.to_vec(),
        );
        p.set_part(
            PART_DOCUMENT,
            format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{W_NS}"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#).into_bytes(),
        );
        p.set_part(
            PART_DOCUMENT_RELS,
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId8" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/><Relationship Id="rId9" Type="http://schemas.microsoft.com/office/2011/relationships/people" Target="people.xml"/></Relationships>"#.to_vec(),
        );
        p.set_part(
            "word/comments.xml",
            format!(r#"<w:comments xmlns:w="{W_NS}"><w:comment w:id="0" w:author="Erika Muster"><w:p><w:r><w:t>Bitte prüfen</w:t></w:r></w:p></w:comment></w:comments>"#).into_bytes(),
        );
        p.set_part(
            "word/people.xml",
            br#"<w15:people xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w15:person w15:author="Erika Muster"/></w15:people>"#.to_vec(),
        );
        p.set_part(
            PART_SETTINGS,
            format!(r#"<w:settings xmlns:w="{W_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:trackRevisions/><w:attachedTemplate r:id="rId1"/></w:settings>"#).into_bytes(),
        );
        p.set_part(
            PART_SETTINGS_RELS,
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate" Target="file:///C:/Users/erika/Vorlage.dotx" TargetMode="External"/></Relationships>"#.to_vec(),
        );
        p.set_part(
            PART_CORE,
            br#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Titel</dc:title><dc:creator>Erika Muster</dc:creator><cp:lastModifiedBy>Max Muster</cp:lastModifiedBy></cp:coreProperties>"#.to_vec(),
        );
        p.set_part(
            PART_APP,
            br#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Template>Normal.dotm</Template><Company>Example GmbH</Company><Pages>1</Pages></Properties>"#.to_vec(),
        );
        p
    }

    fn doc(p: &Package) -> String {
        String::from_utf8(p.get_part(PART_DOCUMENT).unwrap().to_vec()).unwrap()
    }

    const REVISED: &str = r#"<w:p><w:pPr><w:jc w:val="center"/><w:pPrChange w:id="9" w:author="A"><w:pPr><w:jc w:val="left"/></w:pPr></w:pPrChange></w:pPr><w:r><w:t xml:space="preserve">Alt </w:t></w:r><w:ins w:id="1" w:author="A"><w:r><w:t>neu</w:t></w:r></w:ins><w:del w:id="2" w:author="A"><w:r><w:delText>weg</w:delText></w:r></w:del><w:r><w:rPr><w:b/><w:rPrChange w:id="3" w:author="A"><w:rPr><w:i/></w:rPr></w:rPrChange></w:rPr><w:t>fett</w:t></w:r></w:p><w:p><w:pPr><w:rPr><w:del w:id="4" w:author="A"/></w:rPr></w:pPr><w:r><w:t>Eins</w:t></w:r></w:p><w:p><w:r><w:t>Zwei</w:t></w:r></w:p><w:tbl><w:tblGrid><w:gridCol w:w="100"/></w:tblGrid><w:tr><w:trPr><w:ins w:id="5" w:author="A"/></w:trPr><w:tc><w:p><w:r><w:t>neue Zeile</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:trPr><w:del w:id="6" w:author="A"/></w:trPr><w:tc><w:p><w:r><w:t>alte Zeile</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:moveFromRangeStart w:id="7" w:name="m"/><w:moveFrom w:id="8" w:author="A"><w:r><w:t>von</w:t></w:r></w:moveFrom><w:moveFromRangeEnd w:id="7"/><w:moveTo w:id="10" w:author="A"><w:r><w:t>nach</w:t></w:r></w:moveTo></w:p>"#;

    #[test]
    fn accept_all_revisions() {
        let mut p = package(REVISED);
        let r = sanitize(
            &mut p,
            &SanitizeOptions {
                revisions: Some(RevisionMode::Accept),
                ..Default::default()
            },
        )
        .unwrap();
        let d = doc(&p);
        assert!(d.contains("<w:t>neu</w:t>"));
        assert!(!d.contains("weg"));
        assert!(!d.contains("Change"), "{d}");
        assert!(d.contains(r#"<w:jc w:val="center"/>"#));
        assert!(d.contains("<w:rPr><w:b/></w:rPr>"), "{d}");
        // "Eins" lost its (deleted) mark and merged into "Zwei".
        assert!(
            d.contains("<w:t>Eins</w:t></w:r><w:r><w:t>Zwei</w:t>"),
            "{d}"
        );
        assert!(d.contains("neue Zeile") && !d.contains("alte Zeile"));
        assert!(d.contains("nach") && !d.contains("von<"));
        assert!(!d.contains("w:ins") && !d.contains("w:del") && !d.contains("w:move"));
        assert_eq!(r.insertions, 1);
        assert_eq!(r.deletions, 1);
        assert_eq!(r.moves, 2);
        assert_eq!(r.property_changes, 2);
        assert_eq!(r.paragraph_marks, 1);
        assert_eq!(r.paragraphs_merged, 1);
        assert_eq!(r.rows_removed, 1);
        assert!(r.track_revisions_disabled);
        assert!(check_package(&p).unwrap().is_clean());
    }

    #[test]
    fn reject_all_revisions() {
        let mut p = package(REVISED);
        let r = sanitize(
            &mut p,
            &SanitizeOptions {
                revisions: Some(RevisionMode::Reject),
                ..Default::default()
            },
        )
        .unwrap();
        let d = doc(&p);
        assert!(!d.contains(">neu<"));
        assert!(
            d.contains("<w:t>weg</w:t>"),
            "deleted text restored as w:t: {d}"
        );
        assert!(!d.contains("delText"));
        assert!(d.contains(r#"<w:jc w:val="left"/>"#), "{d}");
        assert!(d.contains("<w:rPr><w:i/></w:rPr><w:t>fett</w:t>"), "{d}");
        // Deleted mark rejected: "Eins" stays its own paragraph.
        assert!(d.contains("<w:t>Eins</w:t></w:r></w:p><w:p>"), "{d}");
        assert!(!d.contains("neue Zeile") && d.contains("alte Zeile"));
        assert!(d.contains("von") && !d.contains("nach"));
        assert!(!d.contains("Change"));
        assert_eq!(r.rows_removed, 1);
        assert_eq!(r.paragraphs_merged, 0);
        assert!(check_package(&p).unwrap().is_clean());
    }

    #[test]
    fn rejected_inserted_paragraph_mark_merges() {
        let body = r#"<w:p><w:pPr><w:rPr><w:ins w:id="1" w:author="A"/></w:rPr></w:pPr><w:r><w:t>A</w:t></w:r></w:p><w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>B</w:t></w:r></w:p>"#;
        let mut p = package(body);
        let r = sanitize(
            &mut p,
            &SanitizeOptions {
                revisions: Some(RevisionMode::Reject),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r.paragraphs_merged, 1);
        let d = doc(&p);
        assert!(
            d.contains(r#"<w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>A</w:t></w:r><w:r><w:t>B</w:t></w:r></w:p>"#),
            "{d}"
        );
    }

    #[test]
    fn comments_are_removed_with_parts_rels_and_content_types() {
        let body = r#"<w:p><w:commentRangeStart w:id="0"/><w:r><w:t>Text</w:t></w:r><w:commentRangeEnd w:id="0"/><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="0"/></w:r></w:p>"#;
        let mut p = package(body);
        let r = sanitize(
            &mut p,
            &SanitizeOptions {
                comments: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r.comments_removed, 1);
        assert_eq!(r.comment_anchors_removed, 3);
        assert_eq!(r.parts_removed, vec!["word/comments.xml".to_string()]);
        let d = doc(&p);
        assert!(!d.contains("comment"), "{d}");
        assert!(
            !d.contains("CommentReference"),
            "empty reference run dropped: {d}"
        );
        assert!(d.contains("<w:t>Text</w:t>"));
        assert!(p.get_part("word/comments.xml").is_none());
        let rels = String::from_utf8(p.get_part(PART_DOCUMENT_RELS).unwrap().to_vec()).unwrap();
        assert!(!rels.contains("comments"));
        let ct = String::from_utf8(p.get_part(PART_CONTENT_TYPES).unwrap().to_vec()).unwrap();
        assert!(!ct.contains("/word/comments.xml"));
        assert!(check_package(&p).unwrap().is_clean());
    }

    #[test]
    fn metadata_is_removed() {
        let mut p = package(r#"<w:p><w:r><w:t>x</w:t></w:r></w:p>"#);
        let r = sanitize(
            &mut p,
            &SanitizeOptions {
                metadata: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            r.metadata_removed,
            vec![
                "creator",
                "lastModifiedBy",
                "Template",
                "Company",
                "attachedTemplate"
            ]
        );
        assert_eq!(r.parts_removed, vec!["word/people.xml".to_string()]);
        let core = String::from_utf8(p.get_part(PART_CORE).unwrap().to_vec()).unwrap();
        assert!(core.contains("Titel") && !core.contains("Muster"));
        let app = String::from_utf8(p.get_part(PART_APP).unwrap().to_vec()).unwrap();
        assert!(app.contains("<Pages>1</Pages>") && !app.contains("Example GmbH"));
        let settings = String::from_utf8(p.get_part(PART_SETTINGS).unwrap().to_vec()).unwrap();
        assert!(!settings.contains("attachedTemplate"));
        let srels = String::from_utf8(p.get_part(PART_SETTINGS_RELS).unwrap().to_vec()).unwrap();
        assert!(!srels.contains("erika"));
        assert!(p.get_part("word/people.xml").is_none());
        assert!(check_package(&p).unwrap().is_clean());
    }

    #[test]
    fn nothing_selected_changes_nothing() {
        let mut p = package(REVISED);
        let before: Vec<(String, Vec<u8>)> = p.parts().map(|(n, b)| (n.into(), b.into())).collect();
        let r = sanitize(&mut p, &SanitizeOptions::default()).unwrap();
        assert_eq!(r, SanitizeReport::default());
        let after: Vec<(String, Vec<u8>)> = p.parts().map(|(n, b)| (n.into(), b.into())).collect();
        assert_eq!(before, after);
    }

    #[test]
    fn resolve_target_handles_relative_paths() {
        assert_eq!(resolve_target("word", "comments.xml"), "word/comments.xml");
        assert_eq!(
            resolve_target("word", "../customXml/item1.xml"),
            "customXml/item1.xml"
        );
        assert_eq!(
            resolve_target("word", "/word/people.xml"),
            "word/people.xml"
        );
    }
}
