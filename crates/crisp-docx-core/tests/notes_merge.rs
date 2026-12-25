//! Documents that have footnotes and endnotes.
use crisp_docx_core::{convert_notes_kind, has_both_note_kinds, merge_notes_kind};
use crisp_docx_core::{NotesKind, Package};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const TYPES: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";

fn part(name: &str, body: &str) -> Vec<u8> {
    format!(r#"<w:{name} xmlns:w="{W}">{body}</w:{name}>"#).into_bytes()
}

fn note(kind: &str, id: i32, body: &str) -> String {
    let mark = format!("<w:r><w:rPr><w:rStyle w:val=\"Note\"/></w:rPr><w:{kind}Ref/></w:r>");
    format!(r#"<w:{kind} w:id="{id}"><w:p>{mark}<w:r><w:t>{body}</w:t></w:r></w:p></w:{kind}>"#)
}

fn separators(kind: &str) -> String {
    let one = |id: i32, name: &str| {
        let body = format!("<w:p><w:r><w:{name}/></w:r></w:p>");
        format!(r#"<w:{kind} w:type="{name}" w:id="{id}">{body}</w:{kind}>"#)
    };
    one(-1, "separator") + &one(0, "continuationSeparator")
}

fn relationship(id: &str, kind: &str, target: &str) -> String {
    format!(r#"<Relationship Id="{id}" Type="{R}/{kind}" Target="{target}"/>"#)
}

fn package(footnotes: &str, endnotes: &str) -> Package {
    let mut p = Package::new();
    let types: String = ["footnotes", "endnotes"]
        .map(|k| format!(r#"<Override PartName="/word/{k}.xml" ContentType="{TYPES}.{k}+xml"/>"#))
        .concat();
    let content = "http://schemas.openxmlformats.org/package/2006/content-types";
    p.set_part(
        "[Content_Types].xml",
        format!(r#"<Types xmlns="{content}">{types}</Types>"#).into_bytes(),
    );
    let refs = |kind: &str, id: i32| format!(r#"<w:r><w:{kind}Reference w:id="{id}"/></w:r>"#);
    let text = refs("footnote", 1) + &refs("endnote", 1) + &refs("footnote", 2);
    p.set_part(
        "word/document.xml",
        part("document", &format!("<w:body><w:p>{text}</w:p></w:body>")),
    );
    let rels = relationship("rId1", "footnotes", "footnotes.xml")
        + &relationship("rId2", "endnotes", "endnotes.xml");
    p.set_part(
        "word/_rels/document.xml.rels",
        format!(r#"<Relationships xmlns="{RELS}">{rels}</Relationships>"#).into_bytes(),
    );
    p.set_part(
        "word/footnotes.xml",
        part("footnotes", &(separators("footnote") + footnotes)),
    );
    p.set_part(
        "word/endnotes.xml",
        part("endnotes", &(separators("endnote") + endnotes)),
    );
    let ids = |kind: &str| {
        format!(r#"<w:{kind}Pr><w:{kind} w:id="-1"/><w:{kind} w:id="0"/></w:{kind}Pr>"#)
    };
    let settings = format!(
        "<w:zoom w:percent=\"100\"/>{}{}<w:compat/>",
        ids("footnote"),
        ids("endnote")
    );
    p.set_part("word/settings.xml", part("settings", &settings));
    p
}

fn both() -> Package {
    let footnotes = note("footnote", 1, "one") + &note("footnote", 2, "two");
    package(&footnotes, &note("endnote", 1, "end"))
}

fn xml<'a>(p: &'a Package, name: &str) -> &'a str {
    std::str::from_utf8(p.get_part(name).unwrap()).unwrap()
}

#[test]
fn both_kinds_become_one() {
    let mut p = both();
    assert!(has_both_note_kinds(&p).unwrap());
    let before = p.clone();
    convert_notes_kind(&mut p, NotesKind::Endnotes).unwrap();
    assert_eq!(p.as_btree(), before.as_btree());

    merge_notes_kind(&mut p, NotesKind::Endnotes).unwrap();
    assert!(!has_both_note_kinds(&p).unwrap());
    let ids: Vec<&str> = xml(&p, "word/document.xml")
        .split("<w:endnoteReference w:id=\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
        .collect();
    assert_eq!(ids, ["2", "1", "3"]);
    assert!(!xml(&p, "word/document.xml").contains("footnoteReference"));
    let notes = separators("endnote")
        + &note("endnote", 1, "end")
        + &note("endnote", 2, "one")
        + &note("endnote", 3, "two");
    assert_eq!(
        xml(&p, "word/endnotes.xml").as_bytes(),
        part("endnotes", &notes)
    );
    // The separators stay, so the settings are still right.
    assert_eq!(
        xml(&p, "word/footnotes.xml").as_bytes(),
        part("footnotes", &separators("footnote"))
    );
    for name in [
        "word/settings.xml",
        "[Content_Types].xml",
        "word/_rels/document.xml.rels",
    ] {
        assert_eq!(p.get_part(name), before.get_part(name));
    }

    let mut p = before;
    merge_notes_kind(&mut p, NotesKind::Footnotes).unwrap();
    assert_eq!(
        xml(&p, "word/document.xml")
            .matches("footnoteReference")
            .count(),
        3
    );
    assert!(xml(&p, "word/footnotes.xml").contains(&note("footnote", 3, "end")));
}

#[test]
fn links_and_images_move_along() {
    let mut p = both();
    let link =
        format!(r#"<w:hyperlink xmlns:r="{R}" r:id="rId1"><w:r><w:t>x</w:t></w:r></w:hyperlink>"#);
    let picture = r#"<v:imagedata xmlns:v="urn:v" xmlns:o="urn:o" o:relid="rId7"/>"#;
    let footnotes = xml(&p, "word/footnotes.xml")
        .replacen("<w:separator/>", &format!("<w:separator/>{picture}"), 1)
        .replace(
            "one</w:t></w:r>",
            &format!("one</w:t></w:r>{link}<w:r>{picture}</w:r>"),
        );
    p.set_part("word/footnotes.xml", footnotes.into_bytes());
    let rels = |list: &str| format!(r#"<Relationships xmlns="{RELS}">{list}</Relationships>"#);
    let image = |id: &str| relationship(id, "image", "media/image1.png");
    let page = |id: &str| relationship(id, "hyperlink", "other.html");
    p.set_part(
        "word/_rels/footnotes.xml.rels",
        rels(&(page("rId1") + &image("rId7"))).into_bytes(),
    );
    p.set_part(
        "word/_rels/endnotes.xml.rels",
        rels(&image("rId1")).into_bytes(),
    );
    merge_notes_kind(&mut p, NotesKind::Endnotes).unwrap();
    let notes = xml(&p, "word/endnotes.xml");
    assert!(notes.contains(r#"r:id="rId2""#) && notes.contains(r#"o:relid="rId3""#));
    let moved = rels(&(image("rId1") + &page("rId2") + &image("rId3")));
    assert_eq!(xml(&p, "word/_rels/endnotes.xml.rels"), moved);
    // A separator uses the image too.
    assert_eq!(
        xml(&p, "word/_rels/footnotes.xml.rels"),
        rels(&image("rId7"))
    );
    assert!(xml(&p, "word/footnotes.xml").contains(r#"o:relid="rId7""#));
}

#[test]
fn namespaces_of_the_notes_are_declared() {
    let mut p = both();
    let mc = "http://schemas.openxmlformats.org/markup-compatibility/2006";
    let declared =
        format!(r#" xmlns:mc="{mc}" xmlns:w14="urn:14" xmlns:x="urn:a" mc:Ignorable="w14">"#);
    let footnotes = xml(&p, "word/footnotes.xml")
        .replacen('>', &declared, 1)
        .replace("<w:p><w:r><w:rPr>", "<w:p w14:paraId=\"12\"><w:r><w:rPr>");
    p.set_part("word/footnotes.xml", footnotes.into_bytes());
    let endnotes = xml(&p, "word/endnotes.xml").replacen('>', " xmlns:x=\"urn:b\">", 1);
    p.set_part("word/endnotes.xml", endnotes.into_bytes());
    merge_notes_kind(&mut p, NotesKind::Endnotes).unwrap();
    let notes = xml(&p, "word/endnotes.xml");
    let root = notes.split('>').next().unwrap();
    for text in [
        "xmlns:w14=\"urn:14\"",
        "mc:Ignorable=\"w14\"",
        "xmlns:x=\"urn:b\"",
    ] {
        assert!(root.contains(text), "{text}: {root}");
    }
    assert_eq!(notes.matches("xmlns:x=\"urn:a\"").count(), 2);
}

#[test]
fn settings_follow_the_part() {
    for target in [NotesKind::Endnotes, NotesKind::Footnotes] {
        let one = [note("footnote", 1, "one"), note("endnote", 1, "end")];
        let mut p = match target {
            NotesKind::Endnotes => package(&one[0], ""),
            _ => package("", &one[1]),
        };
        let text = xml(&p, "word/document.xml").replace("endnoteReference", "footnoteReference");
        let text = match target {
            NotesKind::Endnotes => text,
            _ => text.replace("footnoteReference", "endnoteReference"),
        };
        p.set_part("word/document.xml", text.into_bytes());
        merge_notes_kind(&mut p, target).unwrap();
        let (gone, kept) = match target {
            NotesKind::Endnotes => ("footnote", "endnote"),
            _ => ("endnote", "footnote"),
        };
        assert!(p.get_part(&format!("word/{gone}s.xml")).is_none());
        let kept = format!(r#"<w:{kept}Pr><w:{kept} w:id="-1"/><w:{kept} w:id="0"/></w:{kept}Pr>"#);
        let settings = part(
            "settings",
            &format!("<w:zoom w:percent=\"100\"/>{kept}<w:compat/>"),
        );
        assert_eq!(xml(&p, "word/settings.xml").as_bytes(), settings);
    }
}

#[test]
fn a_reference_without_a_note_stays() {
    let mut p = both();
    let text = xml(&p, "word/document.xml").replace("Reference w:id=\"2\"", "Reference w:id=\"9\"");
    p.set_part("word/document.xml", text.into_bytes());
    merge_notes_kind(&mut p, NotesKind::Endnotes).unwrap();
    assert!(xml(&p, "word/document.xml").contains("<w:footnoteReference w:id=\"9\"/>"));
}
