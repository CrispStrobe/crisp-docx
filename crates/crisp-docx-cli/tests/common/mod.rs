//! Helpers for the CLI integration tests: build small `.docx` fixtures on
//! disk and run the `crisp-docx` binary.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use crisp_docx_core::Package;
use serde_json::Value;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A fresh, empty scratch directory for one test.
pub fn scratch(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "crisp-docx-cli-test-{}-{name}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

const CT_BASE: &str = r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>"#;

const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;

const STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="24"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#;

/// Wrap body XML into a `w:document`.
pub fn document(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{W_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#
    )
}

/// Extra parts: (name, bytes, content-type override, document relationship type).
pub struct Extra<'a> {
    pub name: &'a str,
    pub xml: String,
    pub content_type: Option<&'a str>,
    pub rel_type: Option<&'a str>,
}

/// Write a docx with the given body and extra parts.
pub fn write_docx(path: &Path, body: &str, extras: &[Extra]) {
    let mut ct = String::from(CT_BASE);
    let mut rels = String::from(
        r#"<Relationship Id="rIdStyles" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#,
    );
    for (i, e) in extras.iter().enumerate() {
        if let Some(t) = e.content_type {
            ct.push_str(&format!(
                r#"<Override PartName="/{}" ContentType="{t}"/>"#,
                e.name
            ));
        }
        if let Some(t) = e.rel_type {
            let target = e.name.strip_prefix("word/").unwrap_or(e.name);
            rels.push_str(&format!(
                r#"<Relationship Id="rIdX{i}" Type="{t}" Target="{target}"/>"#
            ));
        }
    }
    let mut pkg = Package::new();
    pkg.set_part(
        "[Content_Types].xml",
        format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">{ct}</Types>"#).into_bytes(),
    );
    pkg.set_part("_rels/.rels", ROOT_RELS.as_bytes().to_vec());
    pkg.set_part("word/document.xml", document(body).into_bytes());
    pkg.set_part("word/styles.xml", STYLES.as_bytes().to_vec());
    pkg.set_part(
        "word/_rels/document.xml.rels",
        format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#).into_bytes(),
    );
    for e in extras {
        pkg.set_part(e.name, e.xml.clone().into_bytes());
    }
    pkg.save(path).unwrap();
}

/// A one-paragraph docx.
pub fn simple_docx(path: &Path, text: &str) {
    write_docx(
        path,
        &format!(
            r#"<w:p w:rsidR="00AB12CD"><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#
        ),
        &[],
    );
}

/// Result of one CLI run.
pub struct Run {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    /// Parse stdout as the single JSON envelope line.
    pub fn envelope(&self) -> Value {
        let lines: Vec<&str> = self.stdout.lines().collect();
        assert_eq!(
            lines.len(),
            1,
            "expected exactly one stdout line, got {:?} (stderr {:?})",
            self.stdout,
            self.stderr
        );
        serde_json::from_str(lines[0]).expect("stdout is JSON")
    }
}

/// Run the binary with the given args.
pub fn run(args: &[&str]) -> Run {
    let out = Command::new(env!("CARGO_BIN_EXE_crisp-docx"))
        .args(args)
        .output()
        .expect("spawn crisp-docx");
    Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// Path → &str for args.
pub fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// Read a part of a docx on disk as a string.
pub fn part(path: &Path, name: &str) -> Option<String> {
    let pkg = Package::open(path).unwrap();
    pkg.get_part(name)
        .map(|b| String::from_utf8_lossy(b).into_owned())
}
