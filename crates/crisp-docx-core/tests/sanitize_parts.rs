//! `sanitize`, quotation marks and typography beyond the main text.
use crisp_docx_core::{normalize_quotes_in_package, sanitize, typography_in_package};
use crisp_docx_core::{Package, QuoteOptions, QuoteStyle, RevisionMode, SanitizeOptions};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn rels(list: &[(&str, &str)]) -> Vec<u8> {
    let mut out = String::from(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    for (i, (kind, target)) in list.iter().enumerate() {
        let mode = if target.starts_with("file:") {
            r#" TargetMode="External""#
        } else {
            ""
        };
        out += &format!(
            r#"<Relationship Id="rId{i}" Type="{OFFICE}/{kind}" Target="{target}"{mode}/>"#
        );
    }
    (out + "</Relationships>").into_bytes()
}

fn part(root: &str, body: &str) -> Vec<u8> {
    format!(r#"<w:{root} xmlns:w="{W}" xmlns:w14="{W14}">{body}</w:{root}>"#).into_bytes()
}

const TEXT: &str = r#"<w:p w14:paraId="0A" w:rsidR="01"><w:commentRangeStart w:id="1"/><w:ins w:id="7" w:author="Someone"><w:r><w:t>"Siehe S. 5"</w:t></w:r></w:ins></w:p>"#;

fn package() -> Package {
    let mut p = Package::new();
    p.set_part(
        "[Content_Types].xml",
        br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#
            .to_vec(),
    );
    p.set_part(
        "_rels/.rels",
        rels(&[
            ("officeDocument", "word/document.xml"),
            ("custom-properties", "docProps/custom.xml"),
            ("metadata/thumbnail", "docProps/thumbnail.jpeg"),
        ]),
    );
    p.set_part("docProps/thumbnail.jpeg", vec![1]);
    p.set_part(
        "docProps/custom.xml",
        br#"<Properties><property name="Client"/></Properties>"#.to_vec(),
    );
    p.set_part("word/embeddings/sheet.xlsx", vec![1]);
    p.set_part(
        "docProps/app.xml",
        b"<Properties><HyperlinkBase>C:/x</HyperlinkBase></Properties>".to_vec(),
    );
    let settings = r#"<w:mailMerge><w:query w:val="C:\list.docx"/></w:mailMerge><w:trackRevisions/><w:rsids><w:rsid w:val="01"/></w:rsids>"#;
    let styles = r#"<w:style w:styleId="a"><w:name w:val="a"/><w:rsid w:val="01"/></w:style>"#;
    for folder in ["word", "word/glossary"] {
        let mut list = vec![
            ("header", "header1.xml"),
            ("footer", "footer1.xml"),
            ("comments", "/custom/../review/threads.xml"),
            ("settings", "settings.xml"),
            ("styles", "styles.xml"),
        ];
        if folder == "word" {
            list.push(("glossaryDocument", "glossary/document.xml"));
        } else {
            list[2].1 = "comments.xml";
        }
        p.set_part(format!("{folder}/_rels/document.xml.rels"), rels(&list));
        let body = format!("<w:body>{TEXT}</w:body>");
        p.set_part(format!("{folder}/document.xml"), part("document", &body));
        p.set_part(format!("{folder}/header1.xml"), part("hdr", TEXT));
        p.set_part(format!("{folder}/footer1.xml"), part("ftr", TEXT));
        p.set_part(format!("{folder}/settings.xml"), part("settings", settings));
        p.set_part(format!("{folder}/styles.xml"), part("styles", styles));
        p.set_part(
            format!("{folder}/_rels/settings.xml.rels"),
            rels(&[("mailMergeSource", "file:///C:/list.docx")]),
        );
    }
    let comment = r#"<w:comment w:id="1" w:author="Someone"><w:p w14:paraId="0B" w:rsidR="01"><w:r><w:t>"x"</w:t></w:r></w:p></w:comment>"#;
    p.set_part("review/threads.xml", part("comments", comment));
    p.set_part("word/glossary/comments.xml", part("comments", comment));
    p
}

fn all_xml(p: &Package) -> String {
    let texts = p
        .parts()
        .map(|(name, bytes)| format!("\n{name}: {}", String::from_utf8_lossy(bytes)));
    texts.collect()
}

#[test]
fn everything_personal_goes_from_every_part() {
    let mut p = package();
    let report = sanitize(
        &mut p,
        &SanitizeOptions {
            comments: true,
            revisions: Some(RevisionMode::Accept),
            metadata: true,
            rsids: true,
        },
    )
    .unwrap();
    let xml = all_xml(&p);
    for gone in [
        "Someone",
        "rsid",
        "paraId",
        "commentRange",
        "list.docx",
        "mailMerge",
        "trackRev",
    ] {
        assert!(!xml.contains(gone), "{gone}: {xml}");
    }
    assert_eq!(xml.matches("Siehe S. 5").count(), 6);
    assert_eq!((report.comments_removed, report.insertions), (2, 6));
    for part in [
        "review/threads.xml",
        "word/glossary/comments.xml",
        "docProps/thumbnail.jpeg",
    ] {
        assert!(p.get_part(part).is_none(), "{part}");
        assert!(report.parts_removed.iter().any(|removed| removed == part));
    }
    let kept = [
        r#"document property "Client""#,
        r#"base address of links "C:/x""#,
        "embedded file word/embeddings/sheet.xlsx",
    ];
    assert_eq!(report.kept, kept);
}

#[test]
fn comments_that_stay_keep_their_threads() {
    let mut p = package();
    let rsids = SanitizeOptions {
        rsids: true,
        ..Default::default()
    };
    let report = sanitize(&mut p, &rsids).unwrap();
    let comments = String::from_utf8_lossy(p.get_part("review/threads.xml").unwrap()).into_owned();
    assert!(comments.contains(r#"w14:paraId="0B""#) && !comments.contains("rsid"));
    // Whoever asks for the rsids only is not told about properties.
    assert!(report.kept.is_empty());
}

#[test]
fn parts_without_a_relationship_are_found() {
    let mut p = package();
    p.remove_part("word/_rels/document.xml.rels");
    p.set_part("word/comments.xml", part("comments", ""));
    p.set_part("word/people.xml", part("people", ""));
    let options = SanitizeOptions {
        comments: true,
        metadata: true,
        rsids: true,
        ..Default::default()
    };
    sanitize(&mut p, &options).unwrap();
    assert!(p.get_part("word/comments.xml").is_none() && p.get_part("word/people.xml").is_none());
    let settings = String::from_utf8_lossy(p.get_part("word/settings.xml").unwrap()).into_owned();
    assert!(!settings.contains("rsid") && !settings.contains("mailMerge"));
    assert!(!String::from_utf8_lossy(p.get_part("word/header1.xml").unwrap()).contains("rsid"));
}

#[test]
fn headers_and_footers_are_typeset() {
    let mut p = package();
    let report =
        normalize_quotes_in_package(&mut p, QuoteStyle::German, QuoteOptions::default()).unwrap();
    let parts = ["word/document.xml", "word/footer1.xml", "word/header1.xml"];
    assert_eq!(
        (report.parts, report.changed),
        (parts.map(String::from).to_vec(), 6)
    );
    typography_in_package(&mut p, &Default::default()).unwrap();
    for part in parts {
        let xml = String::from_utf8_lossy(p.get_part(part).unwrap()).into_owned();
        assert!(xml.contains("„Siehe S.\u{a0}5“"), "{xml}");
    }
    // Comments are what other people wrote.
    let comments = String::from_utf8_lossy(p.get_part("review/threads.xml").unwrap()).into_owned();
    assert!(comments.contains(r#""x""#));
}
