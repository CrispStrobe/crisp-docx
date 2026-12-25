//! Turn all notes into one kind where a document has both, and keep the settings
//! of the document in step with its note parts.

use std::collections::HashMap;

use crate::error::{Error, Result};
use crate::note_styles::use_note_styles;
use crate::notes_kind::{convert_notes_kind, NotesKind};
use crate::ns::{PART_DOCUMENT, PART_ENDNOTES, PART_FOOTNOTES};
use crate::package::Package;
use crate::xml_tree::{unescape, Document, Elem, Node};

const PART_SETTINGS: &str = "word/settings.xml";
const EMPTY_RELS: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#;

pub(crate) fn names(target: NotesKind) -> (&'static str, &'static str) {
    match target {
        NotesKind::Endnotes => ("footnote", "endnote"),
        NotesKind::Footnotes => ("endnote", "footnote"),
    }
}

fn parse(pkg: &Package, part: &str) -> Result<Option<Document>> {
    let bytes = pkg.get_part(part);
    bytes.map(|b| Document::parse(b, part)).transpose()
}

/// Whether the document has notes of both kinds, so that
/// [`convert_notes_kind`] leaves it as it is.
pub fn has_both_note_kinds(pkg: &Package) -> Result<bool> {
    for (part, note) in [(PART_FOOTNOTES, "footnote"), (PART_ENDNOTES, "endnote")] {
        let doc = parse(pkg, part)?;
        if !doc.is_some_and(|d| d.root.elems().any(|e| is_normal(e, note))) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Like [`convert_notes_kind`], and where the document has notes of both kinds, those
/// of the other kind join those of `target`. They get new ids and keep their
/// formatting, links and images, and the styles for notes of their new kind if the
/// document has them; Word numbers them by their place in the text. The
/// separators of both kinds stay. Nothing is changed if there is an error.
pub fn merge_notes_kind(pkg: &mut Package, target: NotesKind) -> Result<()> {
    if !has_both_note_kinds(pkg)? {
        return convert_notes_kind(pkg, target);
    }
    let (from, to) = names(target);
    let parts = [from, to].map(|kind| format!("word/{kind}s.xml"));
    let rels = [from, to].map(|kind| format!("word/_rels/{kind}s.xml.rels"));
    let missing = |part: &str| Error::InvalidPackage {
        path: part.into(),
        reason: "missing part".into(),
    };
    let read = |part: &str| parse(pkg, part)?.ok_or_else(|| missing(part));
    let (mut source, mut dest) = (read(&parts[0])?, read(&parts[1])?);
    let mut text = read(PART_DOCUMENT)?;
    let mut source_rels = parse(pkg, &rels[0])?;
    let had_rels = pkg.get_part(&rels[1]).is_some();
    let mut dest_rels = match parse(pkg, &rels[1])? {
        Some(rels) => rels,
        None => Document::parse(EMPTY_RELS, &rels[1])?,
    };
    let prefix = source.root.prefix().to_vec();
    if dest.root.prefix() != prefix || text.root.prefix() != prefix {
        return Err(Error::InvalidPackage {
            path: (&parts[0]).into(),
            reason: "the note parts use other namespace prefixes than the text".into(),
        });
    }

    let mut moved = Vec::new();
    source.root.children.retain_mut(|node| match node {
        Node::Elem(e) if is_normal(e, from) => {
            moved.push(std::mem::take(e));
            false
        }
        _ => true,
    });

    // New ids, for the notes and for what they link to.
    let highest = dest.root.elems().filter_map(note_id).max();
    let first = highest.unwrap_or(0).max(0) + 1;
    let mut ids = HashMap::new();
    let mut links = Links::new(source_rels.as_ref(), &dest_rels);
    let local = share_namespaces(&source.root, &mut dest.root);
    for (new, note) in (first..).zip(&mut moved) {
        let old = note_id(note).ok_or_else(|| Error::InvalidPackage {
            path: (&parts[0]).into(),
            reason: "a note without an id".into(),
        })?;
        ids.insert(old, new);
        walk(note, &mut |e| {
            rename(e, from, to, &["", "Ref"]);
            links.follow(e);
        });
        set_note_id(note, new);
        for (name, value) in &local {
            if note.attr(name).is_none() {
                note.attrs.push((name.clone(), value.clone()));
            }
        }
    }
    dest.root.self_closing = false;
    dest.root.children.extend(moved.into_iter().map(Node::Elem));
    walk(&mut text.root, &mut |e| {
        if is_word(e, &format!("{from}Reference")) {
            // A reference without a note stays what it is.
            if let Some(&new) = note_id(e).and_then(|old| ids.get(&old)) {
                rename(e, from, to, &["Reference"]);
                set_note_id(e, new);
            }
        }
    });
    let has_links = !links.new_ids.is_empty();
    if let Some(rels) = &mut source_rels {
        links.move_to(rels, &mut dest_rels, &mut source.root);
    }

    pkg.set_part(&parts[0], source.to_bytes());
    pkg.set_part(&parts[1], dest.to_bytes());
    pkg.set_part(PART_DOCUMENT, text.to_bytes());
    if has_links {
        if let Some(source_rels) = source_rels {
            pkg.set_part(&rels[0], source_rels.to_bytes());
        }
    }
    if has_links || had_rels {
        pkg.set_part(&rels[1], dest_rels.to_bytes());
    }
    use_note_styles(pkg, target);
    Ok(())
}

/// The settings after the separators of one kind have become those of the other, or
/// `None` if they say nothing about them. They list the separators by id; an entry
/// for a part that is gone is an error in the file.
pub(crate) fn settings_for(pkg: &Package, target: NotesKind) -> Result<Option<Vec<u8>>> {
    let Some(mut doc) = parse(pkg, PART_SETTINGS)? else {
        return Ok(None);
    };
    let (from, to) = names(target);
    let prefix = String::from_utf8_lossy(doc.root.prefix()).into_owned();
    let name = |local: String| match &*prefix {
        "" => local.into_bytes(),
        prefix => format!("{prefix}:{local}").into_bytes(),
    };
    let (old, new) = (name(format!("{from}Pr")), name(format!("{to}Pr")));
    let mut changed = false;
    let mut take = |properties: &mut Elem, kind: &str| {
        let mut entries = Vec::new();
        properties.children.retain_mut(|node| match node {
            Node::Elem(e) if is_word(e, kind) => {
                entries.push(std::mem::take(e));
                changed = true;
                false
            }
            _ => true,
        });
        entries
    };
    if let Some(properties) = doc.root.child_mut(&new) {
        take(properties, to);
    }
    let mut entries = match doc.root.child_mut(&old) {
        Some(properties) => take(properties, from),
        None => Vec::new(),
    };
    if !changed {
        return Ok(None);
    }
    if !entries.is_empty() {
        if doc.root.child_index(&new).is_none() {
            // Footnotes come before endnotes.
            let place = doc.root.child_index(&old).unwrap_or(0);
            let place = place + usize::from(target == NotesKind::Endnotes);
            let properties = Node::Elem(Elem::new(new.clone()));
            doc.root.children.insert(place, properties);
        }
        if let Some(properties) = doc.root.child_mut(&new) {
            for entry in &mut entries {
                rename(entry, from, to, &[""]);
            }
            properties
                .children
                .extend(entries.into_iter().map(Node::Elem));
        }
    }
    // Nothing else was in it.
    doc.root.children.retain(|node| match node {
        Node::Elem(e) => (e.name != old && e.name != new) || e.elems().next().is_some(),
        _ => true,
    });
    Ok(Some(doc.to_bytes()))
}

fn is_word(e: &Elem, local: &str) -> bool {
    e.local() == local.as_bytes()
}

/// A note that was written, not a separator.
fn is_normal(e: &Elem, note: &str) -> bool {
    let kind = e.attrs.iter().find(|(k, _)| k.ends_with(b":type"));
    is_word(e, note) && kind.map_or(true, |(_, v)| v == b"normal")
}

fn note_id(e: &Elem) -> Option<i64> {
    let (_, id) = e.attrs.iter().find(|(k, _)| k.ends_with(b":id"))?;
    std::str::from_utf8(id).ok()?.trim().parse().ok()
}

fn set_note_id(e: &mut Elem, id: i64) {
    if let Some((_, value)) = e.attrs.iter_mut().find(|(k, _)| k.ends_with(b":id")) {
        *value = id.to_string().into_bytes();
    }
}

pub(crate) fn walk(e: &mut Elem, f: &mut impl FnMut(&mut Elem)) {
    f(e);
    for node in &mut e.children {
        if let Node::Elem(child) = node {
            walk(child, f);
        }
    }
}

fn rename(e: &mut Elem, from: &str, to: &str, endings: &[&str]) {
    for ending in endings {
        if is_word(e, &format!("{from}{ending}")) {
            let at = e.name.len() - e.local().len();
            e.name.truncate(at);
            e.name.extend_from_slice(format!("{to}{ending}").as_bytes());
            return;
        }
    }
}

/// Declare what the notes need on the root they move to. Returns the declarations
/// that mean something else there and have to stand on each note.
fn share_namespaces(source: &Elem, dest: &mut Elem) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut local = Vec::new();
    for (name, value) in &source.attrs {
        if name != b"xmlns" && !name.starts_with(b"xmlns:") {
            continue;
        }
        match dest.attr(name) {
            None => dest.attrs.push((name.clone(), value.clone())),
            Some(there) if there != &value[..] => local.push((name.clone(), value.clone())),
            Some(_) => {}
        }
    }
    // Extensions that older programs may ignore, such as w14.
    let Some(ignorable) = source.attr(b"mc:Ignorable") else {
        return local;
    };
    let mut all = unescape(dest.attr(b"mc:Ignorable").unwrap_or_default()).to_string();
    for prefix in unescape(ignorable).split_whitespace() {
        if !all.split_whitespace().any(|p| p == prefix) {
            all.push(' ');
            all.push_str(prefix);
        }
    }
    dest.set_attr(b"mc:Ignorable", all.trim());
    local
}

/// The relationships that the moved notes use.
struct Links {
    old_ids: Vec<Vec<u8>>,
    /// Old id, new id.
    new_ids: Vec<(Vec<u8>, String)>,
    next: usize,
}

impl Links {
    fn new(source: Option<&Document>, dest: &Document) -> Self {
        let ids = |doc: &Document| -> Vec<Vec<u8>> {
            let ids = doc.root.elems().filter_map(|e| e.attr(b"Id"));
            ids.map(<[u8]>::to_vec).collect()
        };
        let number = |id: &Vec<u8>| -> Option<usize> {
            let id = std::str::from_utf8(id).ok()?;
            id.strip_prefix("rId")?.parse().ok()
        };
        Links {
            old_ids: source.map(ids).unwrap_or_default(),
            new_ids: Vec::new(),
            next: ids(dest).iter().filter_map(number).max().unwrap_or(0) + 1,
        }
    }

    /// Whether an attribute can name a relationship: `r:id`, `r:embed` and so on.
    fn is_link(name: &[u8]) -> bool {
        const NAMES: [&[u8]; 11] = [
            b"id", b"embed", b"link", b"pict", b"href", b"relid", b"blip", b"dm", b"lo", b"qs",
            b"cs",
        ];
        let mut halves = name.splitn(2, |&b| b == b':');
        let (prefix, local) = (halves.next(), halves.next());
        prefix != Some(b"w") && local.is_some_and(|local| NAMES.contains(&local))
    }

    fn follow(&mut self, e: &mut Elem) {
        for (name, value) in &mut e.attrs {
            if !Self::is_link(name) || !self.old_ids.contains(value) {
                continue;
            }
            let known = self.new_ids.iter().find(|(old, _)| old == value);
            let new = match known {
                Some((_, new)) => new.clone(),
                None => {
                    let new = format!("rId{}", self.next);
                    self.next += 1;
                    self.new_ids.push((value.clone(), new.clone()));
                    new
                }
            };
            *value = new.into_bytes();
        }
    }

    /// Both parts are in the same folder, so the targets stay as they are.
    fn move_to(&self, source: &mut Document, dest: &mut Document, rest: &mut Elem) {
        let mut still_used = Vec::new();
        walk(rest, &mut |e| {
            let links = e.attrs.iter().filter(|(name, _)| Self::is_link(name));
            still_used.extend(links.map(|(_, value)| value.clone()));
        });
        for (old, new) in &self.new_ids {
            let relationship = |e: &Elem| e.attr(b"Id") == Some(old);
            if let Some(e) = source.root.elems().find(|e| relationship(e)) {
                let mut e = e.clone();
                e.set_attr(b"Id", new);
                dest.root.self_closing = false;
                dest.root.children.push(Node::Elem(e));
            }
            if !still_used.contains(old) {
                source
                    .root
                    .children
                    .retain(|node| !matches!(node, Node::Elem(e) if relationship(e)));
            }
        }
    }
}
