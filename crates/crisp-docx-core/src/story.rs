//! Replace the text of paragraphs with a translation and keep everything else.
//!
//! [`crate::replace_paragraph_texts`] and [`crate::replace_paragraph_runs`]
//! rebuild a paragraph from the few things they know. A [`Story`] works the
//! other way round: whatever is not text stays verbatim and moves to the place
//! in the new text that matches its place in the old one.
//!
//! - **Anchors** have a position but no text: images, note, comment and index
//!   marks, formulas, page breaks, bookmarks, deleted text. An anchor follows
//!   the word before it.
//! - **Spans** wrap text: hyperlinks, fields, content controls, tracked
//!   insertions. A span goes around the words that match its own.
//!
//! What matches is up to the caller, as word links ([`WordLinks`]) from an
//! aligner or an estimate.
//!
//! Paragraphs in text boxes count as paragraphs of their own, before the one
//! that contains the box. Paragraphs without a translation are not touched.
//!
//! After the paragraphs come the descriptions of images and tables, which programs
//! read aloud. They are attributes without formatting.
//!
//! Charts and SmartArt are stories, too ([`Story::drawing_parts`]). Their
//! paragraphs, and the names of series and categories, only get the new text.

use std::collections::HashSet;
use std::ops::Range;

use crate::description;
use crate::drawing;
use crate::error::{Error, Result};
use crate::ns::{PART_DOCUMENT, PART_DOCUMENT_RELS};
use crate::package::Package;
use crate::steps::Cx;
use crate::xml_tree::{escape, unescape, Document, Elem, Node};

/// The words of a text and its translation, and which belong together.
#[derive(Debug, Clone, Default)]
pub struct WordLinks {
    /// Character range of each word of the source text, in order.
    pub src_words: Vec<Range<usize>>,
    /// Character range of each word of the translation, in order.
    pub tgt_words: Vec<Range<usize>>,
    /// Pairs of indices into `src_words` and `tgt_words`.
    pub links: Vec<(usize, usize)>,
}

impl WordLinks {
    /// Divide the words that a span starts or ends in, such as the "1.2" of a
    /// caption whose digits are one field each, and in the same way the word of
    /// the translation that has the same letters and digits ("1,2"), or at least
    /// the number that a field shows ("Page1" and "Seite1").
    fn divide(&mut self, borders: &[usize], src: &[char], tgt: &[char]) {
        for s in (0..self.src_words.len()).rev() {
            let word = self.src_words[s].clone();
            let mut cuts: Vec<usize> = borders
                .iter()
                .filter(|&&b| word.start < b && b < word.end)
                .map(|b| b - word.start)
                .collect();
            cuts.sort_unstable();
            cuts.dedup();
            let same = |t: &Range<usize>| {
                t.len() == word.len()
                    && tgt.get(t.clone()).is_some_and(|t| {
                        let pairs = t.iter().zip(&src[word.clone()]);
                        pairs
                            .into_iter()
                            .all(|(a, b)| a == b || !a.is_alphanumeric() && !b.is_alphanumeric())
                    })
            };
            let linked = |t: usize| self.links.contains(&(s, t));
            let t = (0..self.tgt_words.len())
                .filter(|&t| !cuts.is_empty() && same(&self.tgt_words[t]))
                .min_by_key(|&t| (!linked(t), t.abs_diff(s)));
            let numbered = || {
                let [cut] = cuts[..] else { return None };
                let places = (0..self.tgt_words.len()).filter_map(|t| {
                    let to = tgt.get(self.tgt_words[t].clone())?;
                    Some((t, number_border(&src[word.clone()], cut, to)?))
                });
                places.min_by_key(|&(t, _)| (!linked(t), t.abs_diff(s)))
            };
            let (t, tgt_cuts) = match (t, numbered()) {
                (Some(t), _) => (t, cuts.clone()),
                (None, Some((t, cut))) => (t, vec![cut]),
                (None, None) => continue,
            };

            let pieces = |word: &Range<usize>, cuts: &[usize]| {
                let from = std::iter::once(0).chain(cuts.iter().copied());
                let to = cuts.iter().copied().chain([word.len()]);
                from.zip(to)
                    .map(|(a, b)| word.start + a..word.start + b)
                    .collect::<Vec<_>>()
            };
            let more = cuts.len();
            let mut links: Vec<(usize, usize)> = (0..=more).map(|k| (s + k, t + k)).collect();
            for &(a, b) in self.links.iter().filter(|&&(a, b)| a != s && b != t) {
                let after = |i: usize, divided: usize| i + if i > divided { more } else { 0 };
                links.push((after(a, s), after(b, t)));
            }
            self.links = links;
            let tgt_word = self.tgt_words[t].clone();
            self.src_words.splice(s..=s, pieces(&word, &cuts));
            self.tgt_words.splice(t..=t, pieces(&tgt_word, &tgt_cuts));
        }
    }
}

/// Where `to` has the border between letters and a number that `word` has at `cut`.
fn number_border(word: &[char], cut: usize, to: &[char]) -> Option<usize> {
    let is_number = |part: &[char]| part.iter().all(|c| c.is_numeric());
    let (first, last) = word.split_at(cut);
    let (cut, neighbours) = match (is_number(first), is_number(last)) {
        (false, true) if to.ends_with(last) => {
            let cut = to.len() - last.len();
            (cut, [first.last()?, to[..cut].last()?])
        }
        (true, false) if to.starts_with(first) => (cut, [last.first()?, to[cut..].first()?]),
        _ => return None,
    };
    // Not a part of a longer number.
    neighbours.iter().all(|c| !c.is_numeric()).then_some(cut)
}

/// Where spans start and end in the text of `items`, which begins at `at`.
fn span_borders(items: &[Item], at: &mut usize, out: &mut Vec<usize>) {
    for item in items {
        match item {
            Item::Text { text, .. } => *at += text.chars().count(),
            Item::Anchor { .. } => {}
            Item::Span { items, .. } => {
                out.push(*at);
                span_borders(items, at, out);
                out.push(*at);
            }
        }
    }
}

/// New text for one paragraph.
#[derive(Debug, Clone)]
pub struct Translation {
    /// The text. `\t` and `\n` become tabs and line breaks. White space around
    /// it is replaced by what the source paragraph has there.
    pub text: String,
    /// Where the words of the source paragraph went. The ranges refer to
    /// [`Story::texts`] and to `text`.
    pub words: WordLinks,
    /// Give each word the character formatting of its source word. Otherwise
    /// the paragraph, and each link or field in it, is formatted evenly like
    /// the longest part of its source.
    pub run_formatting: bool,
}

/// The parts of a document with text that readers see.
pub(crate) const STORY_KINDS: [&str; 5] = ["footnotes", "endnotes", "header", "footer", "comments"];

/// The charts and SmartArt graphics of such a part.
pub(crate) const DRAWING_KINDS: [&str; 4] = ["chart", "chartEx", "diagramData", "diagramDrawing"];

/// A part of the document with paragraphs, such as `word/document.xml`.
#[derive(Debug, Clone)]
pub struct Story {
    part: String,
    doc: Document,
}

impl Story {
    /// The parts with text that readers see: the main text first, then its
    /// footnotes, endnotes, headers, footers and comments.
    pub fn parts(pkg: &Package) -> Result<Vec<String>> {
        let mut out = vec![PART_DOCUMENT.to_string()];
        let Some(rels) = pkg.get_part(PART_DOCUMENT_RELS) else {
            return Ok(out);
        };
        let rels = Document::parse(rels, PART_DOCUMENT_RELS)?;
        for kind in STORY_KINDS {
            out.extend(related(pkg, &rels, PART_DOCUMENT, &[kind]));
        }
        Ok(out)
    }

    /// The main text, notes, headers and footers: what is printed.
    pub(crate) fn text_parts(pkg: &Package) -> Result<Vec<String>> {
        let mut parts = crate::sanitize::story_parts(pkg)?;
        let mut others = related_parts(pkg, PART_DOCUMENT, &["comments"])?;
        others.push("word/comments.xml".to_string());
        if let Some(glossary) = Self::glossary_part(pkg)? {
            others.extend(related_parts(pkg, &glossary, &STORY_KINDS)?);
            others.push(glossary);
        }
        parts.retain(|part| !others.contains(part));
        Ok(parts)
    }

    /// The charts and SmartArt graphics of a part of [`Story::parts`], with the
    /// shapes that are drawn onto charts.
    pub fn drawing_parts(pkg: &Package, part: &str) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for drawing in related_parts(pkg, part, &DRAWING_KINDS)? {
            let shapes = related_parts(pkg, &drawing, &["chartUserShapes"])?;
            out.push(drawing);
            out.extend(shapes);
        }
        Ok(out)
    }

    /// The path of the part.
    pub fn part(&self) -> &str {
        &self.part
    }

    /// Whether these are the footnotes or the endnotes.
    pub fn is_notes(&self) -> bool {
        matches!(self.doc.root.local(), b"footnotes" | b"endnotes")
    }

    /// The part with the building blocks of the document. Among them are the hints
    /// that empty content controls show.
    pub fn glossary_part(pkg: &Package) -> Result<Option<String>> {
        let Some(rels) = pkg.get_part(PART_DOCUMENT_RELS) else {
            return Ok(None);
        };
        let rels = Document::parse(rels, PART_DOCUMENT_RELS)?;
        Ok(related(pkg, &rels, PART_DOCUMENT, &["glossaryDocument"]).pop())
    }

    /// Whether these are the comments.
    pub fn is_comments(&self) -> bool {
        self.doc.root.local() == b"comments"
    }

    /// Whether this is a chart or a SmartArt graphic.
    fn is_drawing(&self) -> bool {
        matches!(
            self.doc.root.local(),
            b"chartSpace" | b"dataModel" | b"drawing" | b"userShapes"
        )
    }

    /// Parse a part of the package.
    pub fn open(pkg: &Package, part: &str) -> Result<Self> {
        let bytes = pkg.get_part(part).ok_or_else(|| Error::InvalidPackage {
            path: part.into(),
            reason: format!("missing part {part}"),
        })?;
        Ok(Story {
            part: part.to_string(),
            doc: Document::parse(bytes, part)?,
        })
    }

    /// The text of every paragraph, with `\t` and `\n` for tabs and line
    /// breaks. Paragraphs without text are empty strings. Then the descriptions of
    /// images and tables, each once.
    pub fn texts(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.is_drawing() {
            drawing::each_text(&mut self.doc.root.clone(), &mut |_, text| out.push(text));
            return out;
        }
        each_paragraph(&self.doc.root, &mut |p| out.push(Paragraph::parse(p).text));
        out.extend(description::all(&self.doc.root));
        out
    }

    /// The ids by which Word knows a paragraph after changes, in the order of
    /// [`Story::texts`], without the descriptions. Charts have none.
    pub fn paragraph_ids(&self) -> Vec<Option<String>> {
        let mut out = Vec::new();
        each_paragraph(&self.doc.root, &mut |p| {
            let id = p.attr(b"w14:paraId").map(String::from_utf8_lossy);
            out.push(id.map(|id| id.into_owned()));
        });
        out
    }

    /// Replace the text of the paragraphs that have a translation. The indices
    /// are those of [`Story::texts`].
    pub fn translate(&mut self, translations: &[Option<Translation>]) -> Result<()> {
        let descriptions = match self.is_drawing() {
            true => Vec::new(),
            false => description::all(&self.doc.root),
        };
        let mut index = 0;
        if self.is_drawing() {
            drawing::each_text(&mut self.doc.root, &mut |e, source| {
                if let Some(Some(translation)) = translations.get(index) {
                    let text = source.trim();
                    if !text.is_empty() {
                        drawing::set_text(e, &source.replacen(text, translation.text.trim(), 1));
                    }
                }
                index += 1;
            });
        }
        each_paragraph_mut(&mut self.doc.root, &mut |p| {
            if let Some(Some(translation)) = translations.get(index) {
                let source = Paragraph::parse(p);
                if !source.text.trim().is_empty() {
                    source.write_translated(p, translation);
                }
            }
            index += 1;
        });
        // Also makes sure that the result is well-formed.
        self.doc = Document::parse(&self.doc.to_bytes(), &self.part)?;
        number_format_changes(&mut self.doc.root);
        // By their text, since images may have changed places.
        let new: Vec<(String, &str)> = descriptions
            .into_iter()
            .zip(translations.iter().skip(index))
            .filter_map(|(old, new)| Some((old, new.as_ref()?.text.trim())))
            .collect();
        if !new.is_empty() {
            description::replace(&mut self.doc.root, &new);
        }
        Ok(())
    }

    pub(crate) fn root(&self) -> &Elem {
        &self.doc.root
    }

    pub(crate) fn root_mut(&mut self) -> &mut Elem {
        &mut self.doc.root
    }

    pub(crate) fn names(&self) -> Cx {
        Cx::new(&self.doc)
    }

    /// The prefix that stands for a namespace in this part.
    pub(crate) fn prefix_for(&self, namespace: &[u8]) -> Option<Vec<u8>> {
        self.doc.prefix_for(namespace)
    }

    /// Put the part back into the package.
    pub fn save(&self, pkg: &mut Package) {
        pkg.set_part(&self.part, self.doc.to_bytes());
    }
}

/// Runs with the formatting of the same source run have copies of its recorded
/// change of formatting. Give the copies ids of their own.
pub(crate) fn number_format_changes(root: &mut Elem) {
    fn id(e: &Elem) -> Option<i32> {
        unescape(e.attr(b"w:id")?).parse().ok()
    }
    fn highest(e: &Elem) -> i32 {
        let below = e.elems().map(highest).max().unwrap_or(0);
        id(e).unwrap_or(0).max(below)
    }
    fn number(e: &mut Elem, seen: &mut HashSet<i32>, next: &mut i32) {
        if e.name == b"w:rPrChange" && id(e).is_some_and(|id| !seen.insert(id)) {
            if let Some(new) = next.checked_add(1) {
                *next = new;
                e.set_attr(b"w:id", &new.to_string());
            }
        }
        for child in &mut e.children {
            if let Node::Elem(child) = child {
                number(child, seen, next);
            }
        }
    }
    let mut next = highest(root);
    number(root, &mut HashSet::new(), &mut next);
}

/// The parts that the relationships of `part` name for one of `kinds`.
pub(crate) fn related_parts(pkg: &Package, part: &str, kinds: &[&str]) -> Result<Vec<String>> {
    let found = relations(pkg, part, kinds)?;
    Ok(sorted_targets(found))
}

/// Like [`related_parts`], with the id of each relationship and in their order.
pub(crate) fn relations(
    pkg: &Package,
    part: &str,
    kinds: &[&str],
) -> Result<Vec<(String, String)>> {
    let (folder, file) = part.rsplit_once('/').unwrap_or(("", part));
    let name = format!("{folder}/_rels/{file}.rels");
    match pkg.get_part(name.trim_start_matches('/')) {
        Some(rels) => Ok(read_relations(
            pkg,
            &Document::parse(rels, &name)?,
            part,
            kinds,
        )),
        None => Ok(Vec::new()),
    }
}

/// The parts that `rels`, the relationships of `part`, name for one of `kinds`.
fn related(pkg: &Package, rels: &Document, part: &str, kinds: &[&str]) -> Vec<String> {
    sorted_targets(read_relations(pkg, rels, part, kinds))
}

fn sorted_targets(relations: Vec<(String, String)>) -> Vec<String> {
    let mut out: Vec<String> = relations.into_iter().map(|(_, target)| target).collect();
    out.sort();
    out.dedup();
    out
}

fn read_relations(
    pkg: &Package,
    rels: &Document,
    part: &str,
    kinds: &[&str],
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for rel in rels.root.elems() {
        let attr = |name: &[u8]| unescape(rel.attr(name).unwrap_or_default());
        let kind = attr(b"Type");
        if !kinds.contains(&kind.rsplit('/').next().unwrap_or_default()) {
            continue;
        }
        let target = attr(b"Target");
        let mut path: Vec<&str> = match target.strip_prefix('/') {
            Some(_) => Vec::new(),
            None => part.split('/').rev().skip(1).collect::<Vec<_>>(),
        };
        path.reverse();
        for step in target.split('/') {
            match step {
                "" | "." => {}
                ".." => drop(path.pop()),
                step => path.push(step),
            }
        }
        let target = path.join("/");
        if pkg.get_part(&target).is_some() {
            out.push((attr(b"Id"), target));
        }
    }
    out
}

/// Visit the paragraphs, those in text boxes before the one around them.
pub(crate) fn each_paragraph(e: &Elem, visit: &mut impl FnMut(&Elem)) {
    for child in e.elems() {
        each_paragraph(child, visit);
    }
    if e.name == b"w:p" {
        visit(e);
    }
}

pub(crate) fn each_paragraph_mut(e: &mut Elem, visit: &mut impl FnMut(&mut Elem)) {
    for child in &mut e.children {
        if let Node::Elem(child) = child {
            each_paragraph_mut(child, visit);
        }
    }
    if e.name == b"w:p" {
        visit(e);
    }
}

// ---------------------------------------------------------------------------
// Source paragraph
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldChar {
    Begin,
    Separate,
    End,
}

/// Special roles of an anchor.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Mark {
    None,
    /// Part of a field that starts or ends in another paragraph.
    Field(FieldChar),
    /// Contains such a part.
    HasField,
    /// `<w:bookmarkStart>` and the like, with the element's family and id.
    RangeStart(Vec<u8>),
    RangeEnd(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpanKind {
    /// A field other than a link: Word replaces its text on update.
    Field,
    Other,
}

#[derive(Debug, Clone)]
enum Item {
    Text {
        text: String,
        rpr: Vec<u8>,
    },
    Anchor {
        xml: Vec<u8>,
        mark: Mark,
    },
    Span {
        kind: SpanKind,
        open: Vec<u8>,
        items: Vec<Item>,
        close: Vec<u8>,
    },
}

impl Item {
    fn anchor(xml: Vec<u8>) -> Item {
        Item::Anchor {
            xml,
            mark: Mark::None,
        }
    }

    /// Items that move as a whole.
    fn block(items: &[Item]) -> Item {
        let has_field = items.iter().any(Item::has_field_part);
        Item::Anchor {
            xml: to_xml(items),
            mark: if has_field {
                Mark::HasField
            } else {
                Mark::None
            },
        }
    }

    /// Whether a field starts or ends here that is not complete here.
    fn has_field_part(&self) -> bool {
        match self {
            Item::Text { .. } => false,
            Item::Anchor { mark, .. } => matches!(mark, Mark::Field(_) | Mark::HasField),
            Item::Span { items, .. } => items.iter().any(Item::has_field_part),
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Item::Text { text, rpr } => write_run(out, text, rpr),
            Item::Anchor { xml, .. } => out.extend_from_slice(xml),
            Item::Span {
                open, items, close, ..
            } => {
                out.extend_from_slice(open);
                items.iter().for_each(|i| i.write(out));
                out.extend_from_slice(close);
            }
        }
    }

    fn push_text(&self, out: &mut String) {
        match self {
            Item::Text { text, .. } => out.push_str(text),
            Item::Anchor { .. } => {}
            Item::Span { items, .. } => items.iter().for_each(|i| i.push_text(out)),
        }
    }

    fn text(&self) -> String {
        let mut out = String::new();
        self.push_text(&mut out);
        out
    }
}

fn to_xml(items: &[Item]) -> Vec<u8> {
    let mut out = Vec::new();
    items.iter().for_each(|i| i.write(&mut out));
    out
}

fn elem_xml(e: &Elem) -> Vec<u8> {
    let mut out = Vec::new();
    e.write(&mut out);
    out
}

/// A run with `text`; `rpr` is a whole `<w:rPr>` element or empty.
fn write_run(out: &mut Vec<u8>, text: &str, rpr: &[u8]) {
    if text.is_empty() {
        return;
    }
    out.extend_from_slice(b"<w:r>");
    out.extend_from_slice(rpr);
    for piece in text.split_inclusive(['\t', '\n']) {
        let words = piece.trim_end_matches(['\t', '\n']);
        // Models may answer with control characters, which XML does not allow.
        let words: String = words.chars().filter(|c| !c.is_control()).collect();
        if !words.is_empty() {
            out.extend_from_slice(b"<w:t xml:space=\"preserve\">");
            out.extend_from_slice(escape(&words).as_bytes());
            out.extend_from_slice(b"</w:t>");
        }
        match piece.as_bytes().last() {
            Some(b'\t') => out.extend_from_slice(b"<w:tab/>"),
            Some(b'\n') => out.extend_from_slice(b"<w:br/>"),
            _ => {}
        }
    }
    out.extend_from_slice(b"</w:r>");
}

/// The items of a container: the paragraph itself, a hyperlink and so on.
fn parse_items(parent: &Elem) -> Vec<Item> {
    let mut out = Vec::new();
    for e in parent.elems() {
        match e.name.as_slice() {
            b"w:r" => parse_run(e, &mut out),
            // Written by the caller, or only a cache of the spelling checker.
            b"w:pPr" | b"w:proofErr" => {}
            b"w:sdt" => match e.child(b"w:sdtContent") {
                Some(content) => {
                    let (mut open, mut close) = (start_tag(e), Vec::new());
                    for part in e.elems().filter(|c| c.name != b"w:sdtContent") {
                        part.write(&mut open);
                    }
                    open.extend(start_tag(content));
                    close.extend_from_slice(b"</w:sdtContent></w:sdt>");
                    push_span(&mut out, SpanKind::Other, open, parse_items(content), close);
                }
                None => out.push(Item::anchor(elem_xml(e))),
            },
            b"w:hyperlink" | b"w:fldSimple" | b"w:ins" | b"w:moveTo" | b"w:smartTag"
            | b"w:customXml" | b"w:dir" | b"w:bdo" => {
                let is_props = |c: &Elem| c.name.ends_with(b"Pr") && c.name != b"w:rPr";
                let mut open = start_tag(e);
                let mut inner = e.clone();
                for props in e.elems().filter(|c| is_props(c)) {
                    props.write(&mut open);
                }
                inner
                    .children
                    .retain(|n| !matches!(n, Node::Elem(c) if is_props(c)));
                let mut close = b"</".to_vec();
                close.extend_from_slice(&e.name);
                close.push(b'>');
                let simple_field = e.name == b"w:fldSimple"
                    && !is_link(&unescape(e.attr(b"w:instr").unwrap_or_default()));
                let kind = if simple_field {
                    SpanKind::Field
                } else {
                    SpanKind::Other
                };
                push_span(&mut out, kind, open, parse_items(&inner), close);
            }
            _ => out.push(Item::Anchor {
                xml: elem_xml(e),
                mark: range_mark(e),
            }),
        }
    }
    group_fields(out)
}

fn push_span(out: &mut Vec<Item>, kind: SpanKind, open: Vec<u8>, items: Vec<Item>, close: Vec<u8>) {
    let span = Item::Span {
        kind,
        open,
        items,
        close,
    };
    // Nothing to match: it moves as a whole.
    if span.text().trim().is_empty() {
        out.push(Item::block(&[span]));
    } else {
        out.push(span);
    }
}

fn start_tag(e: &Elem) -> Vec<u8> {
    let bare = Elem {
        children: Vec::new(),
        self_closing: false,
        ..e.clone()
    };
    let mut out = elem_xml(&bare);
    out.truncate(out.len() - e.name.len() - 3); // "</name>"
    out
}

fn is_link(instruction: &str) -> bool {
    instruction
        .trim_start()
        .to_ascii_uppercase()
        .starts_with("HYPERLINK")
}

/// Bookmarks, comment ranges and similar pairs around a stretch of text.
fn range_mark(e: &Elem) -> Mark {
    let key = |family: &[u8]| {
        let mut key = family.to_vec();
        key.push(b' ');
        key.extend_from_slice(e.attr(b"w:id").unwrap_or_default());
        key
    };
    if let Some(family) = e.name.strip_suffix(b"Start") {
        Mark::RangeStart(key(family))
    } else if let Some(family) = e.name.strip_suffix(b"End") {
        Mark::RangeEnd(key(family))
    } else {
        Mark::None
    }
}

fn parse_run(run: &Elem, out: &mut Vec<Item>) {
    let rpr = run.child(b"w:rPr").map(elem_xml).unwrap_or_default();
    let push_text = |out: &mut Vec<Item>, new: &str| match out.last_mut() {
        Some(Item::Text { text, rpr: last }) if *last == rpr => text.push_str(new),
        _ => out.push(Item::Text {
            text: new.to_string(),
            rpr: rpr.clone(),
        }),
    };
    for e in run.elems() {
        match e.name.as_slice() {
            b"w:t" => {
                let text = e.text();
                if !text.is_empty() {
                    push_text(out, &text);
                }
            }
            b"w:tab" => push_text(out, "\t"),
            b"w:cr" => push_text(out, "\n"),
            b"w:br" if !matches!(e.attr(b"w:type"), Some(b"page" | b"column")) => {
                push_text(out, "\n")
            }
            b"w:noBreakHyphen" => push_text(out, "\u{2011}"),
            // Properties of the run; hints that belong to the old text.
            b"w:rPr" | b"w:softHyphen" | b"w:lastRenderedPageBreak" => {}
            // The annotated text; the reading above it has no translation.
            b"w:ruby" => {
                for r in e.child(b"w:rubyBase").into_iter().flat_map(Elem::elems) {
                    parse_run(r, out);
                }
            }
            _ => {
                let mut xml = b"<w:r>".to_vec();
                xml.extend_from_slice(&rpr);
                e.write(&mut xml);
                xml.extend_from_slice(b"</w:r>");
                let mark = match (e.name.as_slice(), e.attr(b"w:fldCharType")) {
                    (b"w:fldChar", Some(b"begin")) => Mark::Field(FieldChar::Begin),
                    (b"w:fldChar", Some(b"separate")) => Mark::Field(FieldChar::Separate),
                    (b"w:fldChar", Some(b"end")) => Mark::Field(FieldChar::End),
                    _ => Mark::None,
                };
                out.push(Item::Anchor { xml, mark });
            }
        }
    }
}

/// Fields are not nested in the XML: `begin`, instruction, `separate`, text and
/// `end` follow each other. Turn those that are complete into spans.
fn group_fields(items: Vec<Item>) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut open: Vec<(usize, Option<usize>)> = Vec::new(); // begin, separate
    for item in items {
        let mark = match &item {
            Item::Anchor {
                mark: Mark::Field(f),
                ..
            } => Some(*f),
            _ => None,
        };
        out.push(item);
        match mark {
            Some(FieldChar::Begin) => open.push((out.len() - 1, None)),
            Some(FieldChar::Separate) => {
                if let Some(field) = open.last_mut() {
                    field.1.get_or_insert(out.len() - 1);
                }
            }
            Some(FieldChar::End) => {
                let Some((begin, separate)) = open.pop() else {
                    continue;
                };
                let mut head = out.split_off(begin);
                let Some(separate) = separate else {
                    let inner = &head[1..head.len() - 1];
                    let has_field = inner.iter().any(Item::has_field_part);
                    out.push(Item::Anchor {
                        xml: to_xml(&head),
                        mark: if has_field {
                            Mark::HasField
                        } else {
                            Mark::None
                        },
                    });
                    continue;
                };
                let mut body = head.split_off(separate - begin + 1);
                let close = body.pop().map(|end| to_xml(&[end])).unwrap_or_default();
                let head = to_xml(&head);
                let kind = if is_link(&instruction(&head)) {
                    SpanKind::Other
                } else {
                    SpanKind::Field
                };
                push_span(&mut out, kind, head, body, close);
            }
            None => {}
        }
    }
    out
}

/// The text of the first `<w:instrText>` in `xml`.
fn instruction(xml: &[u8]) -> String {
    let xml = String::from_utf8_lossy(xml);
    let text = xml.split_once("<w:instrText").and_then(|(_, rest)| {
        let rest = rest.split_once('>')?.1;
        Some(rest.split_once('<')?.0.to_string())
    });
    text.unwrap_or_default()
}

struct Paragraph {
    items: Vec<Item>,
    text: String,
}

impl Paragraph {
    fn parse(p: &Elem) -> Self {
        let items = parse_items(p);
        let mut text = String::new();
        items.iter().for_each(|i| i.push_text(&mut text));
        Paragraph { items, text }
    }

    fn write_translated(&self, p: &mut Elem, translation: &Translation) {
        let core = self.text.trim();
        let (lead, trail) = self.text.split_once(core).unwrap_or(("", ""));
        let new = translation.text.trim();
        let target = format!("{lead}{new}{trail}");

        // The word ranges refer to the text before trimming.
        let cut = translation.text.chars().count() - translation.text.trim_start().chars().count();
        let (lead_len, new_len) = (lead.chars().count(), new.chars().count());
        let shift = |c: usize| c.saturating_sub(cut).min(new_len) + lead_len;
        let src_chars: Vec<char> = self.text.chars().collect();
        let chars: Vec<char> = target.chars().collect();
        let mut words = translation.words.clone();
        for w in &mut words.tgt_words {
            *w = shift(w.start)..shift(w.end);
        }
        let mut borders = Vec::new();
        span_borders(&self.items, &mut 0, &mut borders);
        words.divide(&borders, &src_chars, &chars);
        let mut layout = Layout {
            src_chars,
            chars,
            src_words: words.src_words.clone(),
            src_share: vec![0; words.src_words.len()],
            src_owner: vec![0; words.src_words.len()],
            src_rpr: vec![Vec::new(); words.src_words.len()],
            tgt_words: words.tgt_words.clone(),
            linked_from: vec![Vec::new(); words.tgt_words.len()],
            linked_to: vec![Vec::new(); words.src_words.len()],
            run_formatting: translation.run_formatting,
            containers: 0,
        };
        for &(s, t) in &words.links {
            if s < layout.linked_to.len() && t < layout.linked_from.len() {
                layout.linked_to[s].push(t);
                layout.linked_from[t].push(s);
            }
        }
        layout.linked_to.iter_mut().for_each(|l| l.sort_unstable());

        let mut at = 0;
        let root = layout.enter(&self.items, &mut at);
        let mut xml = Vec::new();
        layout.write(&root, 0..layout.chars.len(), &mut xml);

        p.children
            .retain(|n| matches!(n, Node::Elem(e) if e.name == b"w:pPr"));
        p.children.push(Node::Raw(xml));
    }
}

// ---------------------------------------------------------------------------
// Target paragraph
// ---------------------------------------------------------------------------

/// A container of the source with its place in the source text.
struct Container<'a> {
    id: usize,
    range: Range<usize>,
    children: Vec<Child<'a>>,
    /// Formatting of the longest text directly in it.
    rpr: Vec<u8>,
}

enum Child<'a> {
    Anchor {
        at: usize,
        xml: &'a [u8],
        mark: &'a Mark,
    },
    Span {
        item: &'a Item,
        kind: SpanKind,
        open: &'a [u8],
        close: &'a [u8],
        inner: Container<'a>,
    },
}

/// What goes to a place in the target text.
enum Piece<'a> {
    Xml(Vec<u8>),
    Span(&'a [u8], &'a Container<'a>, &'a [u8]),
}

struct Layout {
    src_chars: Vec<char>,
    chars: Vec<char>, // target text
    src_words: Vec<Range<usize>>,
    src_share: Vec<usize>, // characters of it in its container's text
    src_owner: Vec<usize>, // container of each source word
    src_rpr: Vec<Vec<u8>>, // and its formatting
    tgt_words: Vec<Range<usize>>,
    linked_from: Vec<Vec<usize>>, // source words of each target word
    linked_to: Vec<Vec<usize>>,
    run_formatting: bool,
    containers: usize,
}

impl Layout {
    /// Number the containers and note where their items stand in the source.
    fn enter<'a>(&mut self, items: &'a [Item], at: &mut usize) -> Container<'a> {
        let id = self.containers;
        self.containers += 1;
        let start = *at;
        let mut children = Vec::new();
        let mut longest = (0, Vec::new());
        for item in items {
            match item {
                Item::Text { text, rpr } => {
                    let range = *at..*at + text.chars().count();
                    let visible = text.chars().filter(|c| !c.is_whitespace()).count();
                    if visible > longest.0 {
                        longest = (visible, rpr.clone());
                    }
                    for (s, w) in self.src_words.iter().enumerate() {
                        // A word belongs to the text that has most of it.
                        let share = w
                            .end
                            .min(range.end)
                            .saturating_sub(w.start.max(range.start));
                        if share > 0 && share >= self.src_share[s] {
                            self.src_share[s] = share;
                            self.src_owner[s] = id;
                            self.src_rpr[s] = rpr.clone();
                        }
                    }
                    *at = range.end;
                }
                Item::Anchor { xml, mark } => children.push(Child::Anchor { at: *at, xml, mark }),
                Item::Span {
                    kind,
                    open,
                    items,
                    close,
                } => children.push(Child::Span {
                    item,
                    kind: *kind,
                    open,
                    close,
                    inner: self.enter(items, at),
                }),
            }
        }
        Container {
            id,
            range: start..*at,
            children,
            rpr: longest.1,
        }
    }

    /// Indices of the source words in a range of the source text.
    fn src_in(&self, range: &Range<usize>) -> Range<usize> {
        let of = |c: usize| {
            self.src_words
                .partition_point(|w| (w.start + w.end) / 2 < c)
        };
        of(range.start)..of(range.end)
    }

    /// Indices of the target words that lie in a range of the target text.
    fn tgt_in(&self, range: &Range<usize>) -> Range<usize> {
        let first = self.tgt_words.partition_point(|w| w.start < range.start);
        let last = self.tgt_words.partition_point(|w| w.end <= range.end);
        first..last.max(first)
    }

    /// The target words that match the source words `src`: of the groups of
    /// words that stand close together, the one with the most links.
    fn matching(&self, src: &Range<usize>, within: &Range<usize>) -> Option<Range<usize>> {
        const GAP: usize = 2;
        let mut best: Option<(usize, Range<usize>)> = None;
        let mut group: Option<(usize, Range<usize>)> = None;
        for t in within.clone() {
            let from = &self.linked_from[t];
            let inside = from.iter().filter(|s| src.contains(s)).count();
            // A word that rather belongs to others does not count.
            if inside == 0 || 2 * inside < from.len() {
                continue;
            }
            group = match group {
                Some((n, words)) if t - words.end <= GAP => Some((n + inside, words.start..t + 1)),
                _ => Some((inside, t..t + 1)),
            };
            if let Some(g) = &group {
                if best.as_ref().map_or(true, |b| g.0 > b.0) {
                    best = Some(g.clone());
                }
            }
        }
        best.map(|b| b.1)
    }

    /// Where the text of `span` stands unchanged in the target, as numbers and
    /// names do: the occurrence nearest to `near`.
    fn verbatim(&self, text: &str, within: &Range<usize>, near: usize) -> Option<Range<usize>> {
        let text: Vec<char> = text.trim().chars().collect();
        let words = self.tgt_words.get(within.clone())?;
        let found = words.iter().filter_map(|w| {
            let end = w.start + text.len();
            let ends_word = words.iter().any(|w| w.end == end);
            (ends_word && self.chars.get(w.start..end) == Some(&text[..])).then_some(w.start..end)
        });
        found.min_by_key(|r| r.start.abs_diff(near))
    }

    /// The place in the target that matches position `at` of the source: after
    /// the word before it, or with `forward` in front of the word after it.
    fn position(&self, at: usize, forward: bool, c: &Container, area: &Range<usize>) -> usize {
        let words = self.src_in(&c.range);
        if words.is_empty() {
            let start = 2 * (at - c.range.start) < c.range.len().max(1);
            return if start { area.start } else { area.end };
        }
        let within = self.tgt_in(area);
        let split = words
            .clone()
            .find(|&s| self.src_words[s].start >= at)
            .unwrap_or(words.end);
        if split == words.start {
            return area.start;
        }
        if split == words.end {
            return area.end;
        }
        let after = |s: usize| {
            let t = self.matching(&(s..s + 1), &within)?;
            Some(self.tgt_words[t.end - 1].end)
        };
        let before = |s: usize| {
            let t = self.matching(&(s..s + 1), &within)?.start;
            if forward {
                return Some(self.tgt_words[t].start);
            }
            Some(if t > within.start {
                self.tgt_words[t - 1].end
            } else {
                area.start
            })
        };
        // The nearest word with a match decides, on either side.
        for distance in 0..words.len() {
            let left = (split > words.start + distance).then(|| split - 1 - distance);
            let right = (split + distance < words.end).then_some(split + distance);
            let (left, right) = (left.and_then(after), right.and_then(before));
            let found = if forward {
                right.or(left)
            } else {
                left.or(right)
            };
            if let Some(place) = found {
                return place;
            }
        }
        area.end
    }

    /// The place for something without matching text, and whether it needs a
    /// space of its own: "a value [x] grows" has one on both sides.
    fn spaced_position(
        &self,
        source: &Range<usize>,
        c: &Container,
        area: &Range<usize>,
    ) -> (usize, bool) {
        let at = source.start;
        let place = self.position(at, false, c, area);
        let is_space = |chars: &[char], i: usize| chars.get(i).is_some_and(|c| c.is_whitespace());
        let free_before = place == 0 || is_space(&self.chars, place - 1);
        if at == 0 || !is_space(&self.src_chars, at - 1) || free_before {
            return (place, false);
        }
        if !is_space(&self.chars, place) || place >= area.end {
            return (place, true);
        }
        let both_sides = is_space(&self.src_chars, source.end) && !is_space(&self.chars, place + 1);
        if both_sides {
            (place, true)
        } else {
            (place + 1, false)
        }
    }

    /// The part of the target text for a span, if there is one.
    fn place_span(
        &self,
        item: &Item,
        kind: SpanKind,
        source: &Range<usize>,
        c: &Container,
        area: &Range<usize>,
        taken: &[Range<usize>],
    ) -> Option<Range<usize>> {
        let is_free = |r: &Range<usize>| taken.iter().all(|t| r.end <= t.start || t.end <= r.start);
        let words = self.src_in(source);
        let within = self.tgt_in(area);
        let chars = |t: Range<usize>| self.tgt_words[t.start].start..self.tgt_words[t.end - 1].end;
        if within.is_empty() {
            return None;
        }
        if words == self.src_in(&c.range) && kind == SpanKind::Other {
            return Some(chars(within)).filter(is_free);
        }
        let matching = self.matching(&words, &within).map(chars);
        let near = matching
            .as_ref()
            .map_or_else(|| self.position(source.start, false, c, area), |m| m.start);
        let verbatim = self.verbatim(&item.text(), &within, near);
        let found = match kind {
            SpanKind::Field => verbatim.or(matching),
            SpanKind::Other => matching.or(verbatim),
        };
        if let Some(range) = found {
            // Another span may have a part of it already.
            let mut free = within
                .filter(|&t| range.start <= self.tgt_words[t].start)
                .take_while(|&t| self.tgt_words[t].end <= range.end)
                .map(|t| self.tgt_words[t].clone())
                .skip_while(|w| !is_free(w))
                .take_while(is_free);
            let first = free.next()?;
            return Some(first.start..free.last().map_or(first.end, |w| w.end));
        }
        if kind == SpanKind::Field {
            return None;
        }
        // Better around words that match nothing than gone.
        let place = self.position(source.start, false, c, area);
        let next: Vec<usize> = within
            .filter(|&t| self.tgt_words[t].start >= place)
            .take_while(|&t| self.linked_from[t].is_empty() && is_free(&self.tgt_words[t]))
            .take(words.len())
            .collect();
        Some(chars(*next.first()?..next.last()? + 1))
    }

    /// Write the target text of `area` with everything that belongs to `c`.
    fn write(&self, c: &Container, area: Range<usize>, out: &mut Vec<u8>) {
        let mut taken: Vec<Range<usize>> = Vec::new();
        let mut pieces: Vec<(Range<usize>, Piece)> = Vec::new();
        let mut spans: Vec<Option<Range<usize>>> = Vec::new();
        // Parts of incomplete fields must keep their order.
        let mut fields_end = area.start;
        for child in &c.children {
            if let Child::Span {
                item, kind, inner, ..
            } = child
            {
                let ordered = item.has_field_part();
                let rest = if ordered { fields_end } else { area.start }..area.end;
                let place = self.place_span(item, *kind, &inner.range, c, &rest, &taken);
                if let (true, Some(place)) = (ordered, &place) {
                    fields_end = place.end;
                }
                taken.extend(place.clone());
                spans.push(place);
            }
        }

        // Anchors must not end up inside a span they were not in.
        let outside = |p: usize, forward: bool| {
            let span = taken.iter().find(|t| t.start < p && p < t.end);
            span.map_or(p, |t| if forward { t.start } else { t.end })
        };
        let next_field = |index: usize, span: usize| {
            let items = c.children[index..].iter().filter_map(|o| match o {
                Child::Span { item, .. } => Some(item.has_field_part()),
                Child::Anchor { .. } => None,
            });
            let mut places = items.zip(&spans[span..]);
            let next = places.find_map(|(ordered, place)| place.as_ref().filter(|_| ordered));
            next.map_or(area.end, |place| place.start)
        };
        let placed = |span: &mut usize| {
            *span += 1;
            spans[*span - 1].clone()
        };
        let mut span = 0;
        let mut last_field = area.start;
        // One space for all that stand at the same place in the source.
        let mut space_at = None;
        let mut spaced = |source: Range<usize>| {
            let (place, space) = self.spaced_position(&source, c, &area);
            let mut xml = Vec::new();
            if space && space_at.replace(source.start) != Some(source.start) {
                write_run(&mut xml, " ", &c.rpr);
            }
            (place, xml)
        };
        for (index, child) in c.children.iter().enumerate() {
            match child {
                Child::Span {
                    item,
                    open,
                    close,
                    inner,
                    ..
                } => match placed(&mut span) {
                    Some(place) => {
                        if item.has_field_part() {
                            last_field = place.end;
                        }
                        pieces.push((place, Piece::Span(open, inner, close)))
                    }
                    // The translation has nothing for it, so the source stays.
                    None => {
                        let (p, space) = spaced(inner.range.clone());
                        let mut p = outside(p, false);
                        if item.has_field_part() {
                            p = p.max(last_field).min(next_field(index, span - 1));
                            last_field = p;
                        }
                        let mut xml = space;
                        item.write(&mut xml);
                        pieces.push((p..p, Piece::Xml(xml)));
                    }
                },
                Child::Anchor { at, xml, mark } => {
                    let mut space = Vec::new();
                    let mut p = match mark {
                        Mark::RangeStart(key) => {
                            let end = c.children[index..].iter().find_map(|o| match o {
                                Child::Anchor {
                                    at,
                                    mark: Mark::RangeEnd(k),
                                    ..
                                } if k == key => Some(*at),
                                _ => None,
                            });
                            self.range_place(*at, end, c, &area).start
                        }
                        Mark::RangeEnd(key) => {
                            let start = c.children[..index].iter().find_map(|o| match o {
                                Child::Anchor {
                                    at,
                                    mark: Mark::RangeStart(k),
                                    ..
                                } if k == key => Some(*at),
                                _ => None,
                            });
                            match start {
                                Some(start) => self.range_place(start, Some(*at), c, &area).end,
                                None => self.position(*at, false, c, &area),
                            }
                        }
                        Mark::Field(_) => self.position(*at, false, c, &area),
                        Mark::None | Mark::HasField => {
                            let place = spaced(*at..*at);
                            space = place.1;
                            place.0
                        }
                    };
                    p = outside(p, matches!(mark, Mark::RangeStart(_)));
                    if let Mark::Field(_) | Mark::HasField = mark {
                        p = p.max(last_field).min(next_field(index, span));
                        last_field = p;
                    }
                    space.extend_from_slice(xml);
                    pieces.push((p..p, Piece::Xml(space)));
                }
            }
        }
        // Stable, so what belongs to the same place keeps its order.
        pieces.sort_by_key(|(place, _)| place.start);

        let mut at = area.start;
        for (place, piece) in pieces {
            self.write_text(c, at..place.start, &taken, out);
            at = at.max(place.end);
            match piece {
                Piece::Xml(xml) => out.extend_from_slice(&xml),
                Piece::Span(open, inner, close) => {
                    out.extend_from_slice(open);
                    self.write(inner, place, out);
                    out.extend_from_slice(close);
                }
            }
        }
        self.write_text(c, at..area.end, &taken, out);
    }

    /// The target of a range between two marks, `end` in another container or
    /// paragraph if `None`.
    fn range_place(
        &self,
        start: usize,
        end: Option<usize>,
        c: &Container,
        area: &Range<usize>,
    ) -> Range<usize> {
        let words = self.src_in(&(start..end.unwrap_or(start)));
        if let Some(end) = end.filter(|_| !words.is_empty()) {
            let all = self.src_in(&c.range);
            let place = self.matching(&words, &self.tgt_in(area));
            if let Some(t) = place {
                let first = words.start == all.start;
                let last = words.end == all.end;
                let from = self.tgt_words[t.start].start;
                let to = self.tgt_words[t.end - 1].end;
                return if first { area.start } else { from }..if last { area.end } else { to };
            }
            let from = self.position(start, true, c, area);
            return from..self.position(end, false, c, area).max(from);
        }
        // Around nothing, both marks go to the same place.
        let p = self.position(start, end.is_none(), c, area);
        p..p
    }

    /// Write text that belongs directly to `c`, in runs of equal formatting.
    fn write_text(
        &self,
        c: &Container,
        area: Range<usize>,
        taken: &[Range<usize>],
        out: &mut Vec<u8>,
    ) {
        if area.is_empty() {
            return;
        }
        let own = |t: usize| {
            let w = &self.tgt_words[t];
            taken.iter().all(|r| w.end <= r.start || r.end <= w.start)
        };
        // The formatting of a target word that has a source word in `c`.
        let direct = |t: usize| {
            let s = self.linked_from[t]
                .iter()
                .find(|&&s| self.src_owner[s] == c.id)?;
            own(t).then(|| self.src_rpr[*s].as_slice())
        };
        let count = self.tgt_words.len();
        let format = |t: usize| {
            if !self.run_formatting {
                return c.rpr.as_slice();
            }
            // Like its neighbour if it has none, first of all the one before.
            direct(t)
                .or_else(|| (0..t).rev().find_map(direct))
                .or_else(|| (t + 1..count).find_map(direct))
                .unwrap_or(&c.rpr)
        };
        let words = self.tgt_words.iter().enumerate();
        let mut words = words
            .filter(|(_, w)| w.start < area.end && area.start < w.end)
            .peekable();
        let mut at = area.start;
        let mut run: (String, &[u8]) = (String::new(), &[]);
        // White space goes with the word before it, at the start with the next.
        let mut current = match words.peek() {
            Some(&(t, _)) => format(t),
            None => {
                let before = self.tgt_words.partition_point(|w| w.end <= area.start);
                if before > 0 {
                    format(before - 1)
                } else {
                    &c.rpr
                }
            }
        };
        let mut push = |range: Range<usize>, rpr, out: &mut Vec<u8>| {
            if run.1 != rpr {
                write_run(out, &run.0, run.1);
                run = (String::new(), rpr);
            }
            run.0.extend(&self.chars[range]);
        };
        for (t, w) in words {
            let (start, end) = (w.start.max(area.start), w.end.min(area.end));
            push(at.min(start)..start, current, out);
            current = format(t);
            push(start..end, current, out);
            at = end;
        }
        push(at..area.end, current, out);
        write_run(out, &run.0, run.1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<Range<usize>> {
        let chars: Vec<char> = text.chars().collect();
        let mut out: Vec<Range<usize>> = Vec::new();
        for (i, c) in chars.iter().enumerate() {
            match out.last_mut() {
                _ if c.is_whitespace() => {}
                Some(w) if w.end == i && c.is_alphanumeric() && chars[i - 1].is_alphanumeric() => {
                    w.end = i + 1
                }
                _ => out.push(i..i + 1),
            }
        }
        out
    }

    fn story(body: &str) -> Story {
        let xml = format!("<w:document><w:body>{body}</w:body></w:document>");
        Story {
            part: "t".into(),
            doc: Document::parse(xml.as_bytes(), "t").unwrap(),
        }
    }

    fn body(story: &Story) -> String {
        let xml = String::from_utf8(story.doc.to_bytes()).unwrap();
        Document::parse(xml.as_bytes(), "t").unwrap();
        let xml = xml.replace(" xml:space=\"preserve\"", "");
        let inner = xml.strip_prefix("<w:document><w:body>").unwrap();
        inner.strip_suffix("</w:body></w:document>").unwrap().into()
    }

    /// Translate one paragraph; `links` are pairs of words such as "house=Haus".
    fn translate(content: &str, target: &str, links: &str) -> String {
        let mut story = story(&format!("<w:p>{content}</w:p>"));
        let source = story.texts().pop().unwrap();
        let (src_words, tgt_words) = (words(&source), words(target));
        let find = |words: &[Range<usize>], text: &str, word: &str| {
            let is = |w: &Range<usize>| text.chars().skip(w.start).take(w.len()).eq(word.chars());
            words
                .iter()
                .position(is)
                .unwrap_or_else(|| panic!("no {word} in {text}"))
        };
        let links = links.split_whitespace().map(|pair| {
            let (s, t) = pair.split_once('=').unwrap();
            (find(&src_words, &source, s), find(&tgt_words, target, t))
        });
        let links = links.collect();
        story
            .translate(&[Some(Translation {
                text: target.into(),
                words: WordLinks {
                    src_words,
                    tgt_words,
                    links,
                },
                run_formatting: true,
            })])
            .unwrap();
        let out = body(&story);
        out.strip_prefix("<w:p>")
            .unwrap()
            .strip_suffix("</w:p>")
            .unwrap()
            .into()
    }

    fn t(text: &str) -> String {
        format!("<w:r><w:t>{text}</w:t></w:r>")
    }

    const B: &str = "<w:rPr><w:b/></w:rPr>";
    const NOTE: &str =
        "<w:r><w:rPr><w:rStyle w:val=\"R\"/></w:rPr><w:footnoteReference w:id=\"2\"/></w:r>";

    #[test]
    fn a_note_follows_its_word_and_keeps_its_formatting() {
        let source = format!("{}{NOTE}{}", t("The court"), t(" rejected it."));
        let links = "court=Gericht rejected=verwarf it=es .=.";
        assert_eq!(
            translate(
                &source,
                "Es verwarf das Gericht.",
                "court=Gericht rejected=verwarf .=."
            ),
            format!("{}{NOTE}{}", t("Es verwarf das Gericht"), t("."))
        );
        assert_eq!(
            translate(&source, "Das Gericht verwarf es.", links),
            format!("{}{NOTE}{}", t("Das Gericht"), t(" verwarf es."))
        );
        // Its own word has no match: next to the nearest one that has.
        assert_eq!(
            translate(&source, "Das Gericht verwarf es.", "rejected=verwarf"),
            format!("{}{NOTE}{}", t("Das Gericht"), t(" verwarf es."))
        );
    }

    #[test]
    fn anchors_at_the_ends_stay_there() {
        let image = "<w:r><w:drawing/></w:r>";
        let source = format!("{image}{}{NOTE}", t("Big house."));
        assert_eq!(
            translate(&source, "Ein großes Haus.", "Big=Haus house=großes"),
            format!("{image}{}{NOTE}", t("Ein großes Haus."))
        );
    }

    #[test]
    fn an_inline_formula_keeps_its_spaces() {
        let x = "<m:oMath><m:r><m:t>x</m:t></m:r></m:oMath>";
        let source = format!("{}{x}{}", t("The value "), t(" grows."));
        let links = "value=Wert grows=wächst";
        assert_eq!(
            translate(&source, "Der Wert wächst.", links),
            format!("{}{}{x}{}", t("Der Wert"), t(" "), t(" wächst."))
        );
        assert_eq!(
            translate(&source, "Der Wert  wächst.", links),
            format!("{}{x}{}", t("Der Wert "), t(" wächst."))
        );
    }

    #[test]
    fn a_link_moves_with_its_words_and_its_formatting() {
        let link = |text: &str| {
            format!("<w:hyperlink r:id=\"rId9\"><w:r>{B}<w:t>{text}</w:t></w:r></w:hyperlink>")
        };
        let source = format!("{}{}{}", t("See the "), link("annual report"), t(" now."));
        assert_eq!(
            translate(
                &source,
                "Jetzt den Bericht des Jahres ansehen.",
                "See=ansehen the=den annual=Jahres report=Bericht now=Jetzt .=."
            ),
            format!(
                "{}{}{}",
                t("Jetzt den "),
                link("Bericht des Jahres"),
                t(" ansehen.")
            )
        );
        // Without a match it takes words that belong to nothing else.
        assert_eq!(
            translate(&source, "Siehe Bericht jetzt.", "See=Siehe now=jetzt .=."),
            format!("{}{}{}", t("Siehe "), link("Bericht"), t(" jetzt."))
        );
        // The whole paragraph is the link.
        assert_eq!(
            translate(&link("Read more"), "Mehr lesen", ""),
            link("Mehr lesen")
        );
    }

    #[test]
    fn field_results_are_found_or_kept() {
        let ch = |kind: &str| format!("<w:r><w:fldChar w:fldCharType=\"{kind}\"/></w:r>");
        let field = |code: &str, text: &str| {
            format!(
                "{}<w:r><w:instrText>{code}</w:instrText></w:r>{}{}{}",
                ch("begin"),
                ch("separate"),
                t(text),
                ch("end")
            )
        };
        let source = format!("{}{}{}", t("On page "), field("PAGE", "7"), t(" of it"));
        // The number, although the aligner names more words.
        assert_eq!(
            translate(&source, "Davon Seite 7", "7=Seite page=Seite it=Davon"),
            format!("{}{}", t("Davon Seite "), field("PAGE", "7"))
        );
        // Word would overwrite any other word on update.
        assert_eq!(
            translate(&source, "Seite davon", "page=Seite it=davon"),
            format!(
                "{}{}{}{}",
                t("Seite"),
                t(" "),
                field("PAGE", "7"),
                t(" davon")
            )
        );
        // Two fields in one word, as in the number of a caption.
        let caption = |dot: &str, name: &str| {
            let (chapter, number) = (field("STYLEREF", "1"), field("SEQ", "2"));
            format!("{}{chapter}{}{number}", t(name), t(dot))
        };
        for (number, dot) in [("1.2", "."), ("1,2", ",")] {
            let mut story = story(&format!("<w:p>{}</w:p>", caption(".", "Table ")));
            let words = WordLinks {
                src_words: vec![0..5, 6..9],
                tgt_words: vec![0..7, 8..11],
                links: vec![(0, 0), (1, 1)],
            };
            let text = format!("Tabelle {number}");
            story
                .translate(&[Some(Translation {
                    text,
                    words,
                    run_formatting: false,
                })])
                .unwrap();
            let expected = format!("<w:p>{}</w:p>", caption(dot, "Tabelle "));
            assert_eq!(body(&story), expected);
        }
        // A number directly behind a word, which is another one in the translation.
        let source = format!("{}{}", t("Page"), field("PAGE", "7"));
        assert_eq!(
            translate(&source, "Seite7", "Page7=Seite7"),
            format!("{}{}", t("Seite"), field("PAGE", "7"))
        );
        // A link field does have a text to translate.
        let source = format!("{}{}", t("Go "), field(" HYPERLINK \"u\"", "home"));
        assert_eq!(
            translate(&source, "Heim gehen", "Go=gehen home=Heim"),
            format!("{}{}", field(" HYPERLINK \"u\"", "Heim"), t(" gehen"))
        );
        // Begins here and ends in another paragraph, as a table of contents does.
        let source = format!("{}{}{}", ch("begin"), ch("separate"), t("One two"));
        assert_eq!(
            translate(&source, "Zwei eins", "One=eins two=Zwei"),
            format!("{}{}{}", ch("begin"), ch("separate"), t("Zwei eins"))
        );
    }

    #[test]
    fn marked_ranges_stay_around_their_words() {
        let start = "<w:commentRangeStart w:id=\"5\"/>";
        let end = "<w:commentRangeEnd w:id=\"5\"/>";
        let source = format!(
            "{}{start}{}{end}{}",
            t("He saw "),
            t("the dog"),
            t(" bark.")
        );
        assert_eq!(
            translate(
                &source,
                "Den Hund sah er bellen.",
                "He=er saw=sah the=Den dog=Hund bark=bellen"
            ),
            format!("{start}{}{end}{}", t("Den Hund"), t(" sah er bellen."))
        );
        // Around nothing, as Word's _GoBack bookmark.
        let source = format!("{}{start}{end}{}", t("He saw"), t(" it."));
        assert_eq!(
            translate(&source, "Er sah es.", "He=Er saw=sah it=es"),
            format!("{}{start}{end}{}", t("Er sah"), t(" es."))
        );
    }

    #[test]
    fn tabs_breaks_and_control_characters() {
        let source =
            "<w:r><w:tab/><w:t>One</w:t><w:br/><w:t>two </w:t><w:br w:type=\"page\"/></w:r>";
        let mut story = story(&format!("<w:p>{source}</w:p>"));
        assert_eq!(story.texts(), ["\tOne\ntwo "]);
        let text = " Eins\n\u{b}zwei & <drei>\n".to_string();
        let words = WordLinks::default();
        story
            .translate(&[Some(Translation {
                text,
                words,
                run_formatting: false,
            })])
            .unwrap();
        assert_eq!(
            body(&story),
            "<w:p><w:r><w:tab/><w:t>Eins</w:t><w:br/><w:t>zwei &amp; &lt;drei&gt; </w:t></w:r>\
             <w:r><w:br w:type=\"page\"/></w:r></w:p>"
        );
    }

    #[test]
    fn other_paragraphs_and_text_boxes() {
        let xml = format!(
            "<w:p><w:pPr><w:jc/></w:pPr>{}<w:r><w:pict><w:p>{}</w:p></w:pict></w:r></w:p><w:p><w:r><w:t>  </w:t></w:r></w:p><w:p/><w:p>{NOTE}{}</w:p>",
            t("Outer"),
            t("Box"),
            t("Same")
        );
        let mut story = story(&xml);
        assert_eq!(story.texts(), ["Box", "Outer", "  ", "", "Same"]);
        let new = |text: &str| {
            Some(Translation {
                text: text.into(),
                words: WordLinks::default(),
                run_formatting: false,
            })
        };
        story
            .translate(&[new("Kasten"), new("Außen"), new("x"), new("x"), None])
            .unwrap();
        let expected = xml.replace("Outer", "Außen").replace("Box", "Kasten");
        assert_eq!(body(&story), expected);
    }

    #[test]
    fn a_footnote_keeps_its_number_in_front() {
        let number = "<w:r><w:footnoteRef/></w:r>";
        let source = format!("{number}{}{}", t(" See "), t("above."));
        assert_eq!(
            translate(&source, "Siehe oben.", "See=oben above=Siehe"),
            format!("{number}{}", t(" Siehe oben."))
        );
    }

    #[test]
    fn parts_follow_the_relationships() {
        let mut pkg = Package::new();
        assert_eq!(Story::parts(&pkg).unwrap(), ["word/document.xml"]);
        let rel = |kind: &str, target: &str| {
            format!("<Relationship Type=\"http://x/relationships/{kind}\" Target=\"{target}\"/>")
        };
        let rels = [
            rel("footer", "footer1.xml"),
            rel("header", "header2.xml"),
            rel("header", "/word/header1.xml"),
            rel("header", "missing.xml"),
            rel("comments", "comments.xml"),
            rel("footnotes", "./footnotes.xml"),
            rel("footnotes", "footnotes.xml"),
        ];
        let rels = format!("<Relationships>{}</Relationships>", rels.concat());
        pkg.set_part(PART_DOCUMENT_RELS, rels.into_bytes());
        let names = ["footnotes", "header1", "header2", "footer1", "comments"];
        let names = names.map(|n| format!("word/{n}.xml"));
        for part in &names {
            pkg.set_part(part, Vec::new());
        }
        let parts = Story::parts(&pkg).unwrap();
        assert_eq!(parts[0], "word/document.xml");
        assert_eq!(parts[1..], names);
    }

    #[test]
    fn deleted_text_is_kept_but_not_translated() {
        let del = "<w:del w:id=\"1\"><w:r><w:delText>old</w:delText></w:r></w:del>";
        let ins = |s: &str| format!("<w:ins w:id=\"2\">{}</w:ins>", t(s));
        let source = format!("{}{del}{}{}", t("A "), ins("new"), t(" car"));
        assert_eq!(
            translate(&source, "Ein neues Auto", "A=Ein new=neues car=Auto"),
            format!("{}{del}{}{}", t("Ein "), ins("neues"), t(" Auto"))
        );
    }

    /// Whatever the links say: the text is there once, every anchor and span is
    /// there once, and fields begin before they end.
    #[test]
    fn copies_of_a_format_change_get_ids_of_their_own() {
        let xml = "<w:p><w:ins w:id=\"9\"/><w:rPrChange w:id=\"4\"/><w:rPrChange w:id=\"4\"/>\
            <w:r><w:rPrChange w:id=\"4\"/></w:r><w:rPrChange w:id=\"5\"/><w:x w:id=\"no\"/></w:p>";
        let mut doc = Document::parse(xml.as_bytes(), "x").unwrap();
        number_format_changes(&mut doc.root);
        let out = String::from_utf8(doc.to_bytes()).unwrap();
        let ids: Vec<&str> = out.split("w:id=\"").skip(1).collect();
        let ids: Vec<&str> = ids.iter().map(|i| i.split('"').next().unwrap()).collect();
        assert_eq!(ids, ["9", "4", "10", "11", "5", "no"]);
    }

    #[test]
    fn deep_nesting_does_not_overflow_the_stack() {
        let package = |tables: usize| {
            let (open, close) = ("<w:tbl><w:tr><w:tc>", "</w:tc></w:tr></w:tbl>");
            let (open, close) = (open.repeat(tables), close.repeat(tables));
            let p = "<w:p><w:r><w:t>Text</w:t></w:r></w:p>";
            let xml = format!("<w:document><w:body>{open}{p}{close}</w:body></w:document>");
            let mut pkg = Package::new();
            pkg.set_part(PART_DOCUMENT, xml.into_bytes());
            pkg
        };
        let translate = move || {
            let mut pkg = package(160);
            let before = pkg.clone();
            let mut story = Story::open(&pkg, PART_DOCUMENT).unwrap();
            assert_eq!(story.texts(), ["Text"]);
            let new = Translation {
                text: "Neu".into(),
                words: WordLinks::default(),
                run_formatting: false,
            };
            story.translate(&[Some(new)]).unwrap();
            story.save(&mut pkg);
            crate::update_bound_text(&mut pkg, &before).unwrap();
            crate::set_language(&mut pkg, None, "ar-SA", &[]).unwrap();
            crate::set_direction(&mut pkg, true).unwrap();
            let error = Story::open(&package(5000), PART_DOCUMENT).unwrap_err();
            assert!(error.to_string().contains("nested"), "{error}");
        };
        // The stack of the main thread on Windows.
        let thread = std::thread::Builder::new().stack_size(1024 * 1024);
        thread.spawn(translate).unwrap().join().unwrap();
    }

    #[test]
    fn charts_and_the_shapes_on_them() {
        let rel = |kind: &str, target: &str| {
            format!(r#"<Relationship Id="r" Type="http://x/{kind}" Target="{target}"/>"#)
        };
        let rels = |inner: String| format!("<Relationships>{inner}</Relationships>").into_bytes();
        let mut pkg = Package::new();
        pkg.set_part("word/document.xml", b"<w:document/>".to_vec());
        let all = rel("chart", "charts/chart1.xml")
            + &rel("diagramData", "/word/diagrams/data1.xml")
            + &rel("chart", "charts/missing.xml")
            + &rel("image", "charts/chart1.xml");
        pkg.set_part(PART_DOCUMENT_RELS, rels(all));
        pkg.set_part(
            "word/charts/_rels/chart1.xml.rels",
            rels(rel("chartUserShapes", "../drawings/drawing1.xml")),
        );
        let chart = b"<c:chartSpace><c:tx><c:v> North </c:v></c:tx></c:chartSpace>".to_vec();
        for part in [
            "charts/chart1.xml",
            "drawings/drawing1.xml",
            "diagrams/data1.xml",
        ] {
            pkg.set_part(format!("word/{part}"), chart.clone());
        }
        let parts = Story::drawing_parts(&pkg, PART_DOCUMENT).unwrap();
        assert_eq!(
            parts,
            [
                "word/charts/chart1.xml",
                "word/drawings/drawing1.xml",
                "word/diagrams/data1.xml"
            ]
        );
        let mut story = Story::open(&pkg, &parts[0]).unwrap();
        assert_eq!(story.texts(), [" North "]);
        let new = Translation {
            text: "Norden".into(),
            words: WordLinks::default(),
            run_formatting: false,
        };
        story.translate(&[None]).unwrap();
        assert_eq!(story.doc.to_bytes(), chart);
        story.translate(&[Some(new)]).unwrap();
        assert_eq!(story.texts(), [" Norden "]);
    }

    #[test]
    fn nothing_is_lost_for_random_paragraphs() {
        struct Random(u64);
        impl Random {
            fn below(&mut self, n: usize) -> usize {
                self.0 = self
                    .0
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (self.0 >> 33) as usize % n
            }
        }
        fn content(
            r: &mut Random,
            depth: usize,
            id: &mut usize,
            marks: &mut Vec<String>,
        ) -> String {
            let mut out = String::new();
            for _ in 0..1 + r.below(5) {
                *id += 1;
                let mark = format!("id=\"{id}\"");
                match r.below(if depth < 3 { 9 } else { 5 }) {
                    0..=2 => {
                        let n = r.below(4);
                        let text: String = (0..n)
                            .map(|_| ["a ", "bc", " 7", ". "][r.below(4)])
                            .collect();
                        let rpr = ["", B][r.below(2)];
                        out += &format!("<w:r>{rpr}<w:t>{text}</w:t></w:r>");
                    }
                    3 => {
                        out += &format!("<w:r><w:drawing {mark}/></w:r>");
                        marks.push(mark);
                    }
                    4 => {
                        let inner = if r.below(2) == 0 {
                            content(r, 9, id, marks)
                        } else {
                            String::new()
                        };
                        out += &format!("<w:bookmarkStart w:id=\"{id}\" {mark}/>{inner}<w:bookmarkEnd w:id=\"{id}\"/>");
                        marks.push(mark);
                    }
                    5 | 6 => {
                        out += &format!(
                            "<w:hyperlink {mark}>{}</w:hyperlink>",
                            content(r, depth + 1, id, marks)
                        );
                        marks.push(mark);
                    }
                    _ => {
                        let ch = |k: &str| format!("<w:r><w:fldChar w:fldCharType=\"{k}\"/></w:r>");
                        let whole = r.below(4);
                        if whole != 1 {
                            out += &ch("begin");
                            out += &format!(
                                "<w:r><w:instrText {mark}>REF</w:instrText></w:r>{}",
                                ch("separate")
                            );
                            marks.push(mark);
                        }
                        out += &content(r, depth + 1, id, marks);
                        if whole != 0 {
                            out += &ch("end");
                        }
                    }
                }
            }
            out
        }
        let mut r = Random(1);
        for round in 0..1500 {
            let mut marks = Vec::new();
            let source = content(&mut r, 0, &mut 0, &mut marks);
            let mut story = story(&format!("<w:p>{source}</w:p>"));
            let text = story.texts().pop().unwrap();
            let target: String = (0..1 + r.below(12))
                .map(|_| ["x ", "yz", " 7", ", ", "a"][r.below(5)])
                .collect();
            if text.trim().is_empty() || target.trim().is_empty() {
                continue;
            }
            let (src_words, tgt_words) = (words(&text), words(&target));
            let links =
                (0..r.below(10)).map(|_| (r.below(src_words.len()), r.below(tgt_words.len())));
            let links = links.collect();
            let count = |xml: &str, what: &str| xml.matches(what).count();
            story
                .translate(&[Some(Translation {
                    text: target.clone(),
                    words: WordLinks {
                        src_words,
                        tgt_words,
                        links,
                    },
                    run_formatting: r.below(2) == 0,
                })])
                .unwrap();
            let out = body(&story);
            let context = format!("round {round}\n{source}\n{target}\n{out}");
            for mark in &marks {
                assert_eq!(count(&out, &format!(" {mark}")), 1, "{mark} in {context}");
            }
            for what in ["\"begin\"", "\"separate\"", "\"end\"", "bookmarkEnd"] {
                assert_eq!(
                    count(&out, what),
                    count(&source, what),
                    "{what} in {context}"
                );
            }
            for id in marks.iter().filter(|m| out.contains(&format!("\" {m}/><"))) {
                let end = format!("<w:bookmarkEnd w:{id}/>");
                if let Some(end) = out.find(&end) {
                    let start = out.find(&format!("<w:bookmarkStart w:{id}"));
                    assert!(start.is_some_and(|s| s < end), "{id} in {context}");
                }
            }
            // Of the source text only the results of lost fields and links remain.
            let new: String = story.texts().pop().unwrap().split_whitespace().collect();
            let mut rest = new.chars();
            let wanted: String = target.split_whitespace().collect();
            assert!(
                wanted.chars().all(|c| rest.any(|r| r == c)),
                "text of {context}"
            );
            // A second pass reads the same structure.
            let open = |xml: &str| {
                let (mut depth, mut lowest) = (0i32, 0i32);
                for part in xml.split("w:fldCharType=").skip(1) {
                    depth += i32::from(part.starts_with("\"begin"))
                        - i32::from(part.starts_with("\"end"));
                    lowest = lowest.min(depth);
                }
                (depth, lowest)
            };
            assert_eq!(open(&out).0, open(&source).0, "fields of {context}");
            assert!(open(&out).1 >= open(&source).1, "fields of {context}");
        }
    }
}
