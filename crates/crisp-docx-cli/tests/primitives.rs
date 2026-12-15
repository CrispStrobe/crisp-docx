//! `typography`, `sanitize`, `notes-check` and the notes part of `check`
//! through the CLI.

mod common;

use common::*;

const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const CT_FOOTNOTES: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml";
const REL_FOOTNOTES: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes";
const CT_COMMENTS: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml";
const REL_COMMENTS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";

fn footnotes(notes: &str) -> Extra<'static> {
    Extra {
        name: "word/footnotes.xml",
        xml: format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{W_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>{notes}</w:footnotes>"#
        ),
        content_type: Some(CT_FOOTNOTES),
        rel_type: Some(REL_FOOTNOTES),
    }
}

fn note(id: u32, text: &str) -> String {
    format!(
        r#"<w:footnote w:id="{id}"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> {text}</w:t></w:r></w:p></w:footnote>"#
    )
}

fn fref(id: u32) -> String {
    format!(r#"<w:r><w:footnoteReference w:id="{id}"/></w:r>"#)
}

#[test]
fn typography_json_counts_and_rule_toggles() {
    let dir = scratch("typo");
    let input = dir.join("in.docx");
    // Runs split mid-pattern: "z." | " B." and "1990" | "-1995".
    write_docx(
        &input,
        &format!(
            r#"<w:p><w:r><w:t>Das gilt z.</w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve"> B. für 1990</w:t></w:r><w:r><w:t>-1995 und S. 12 - mit 10 km...</w:t></w:r>{}</w:p>"#,
            fref(1)
        ),
        &[footnotes(&note(1, "Vgl. ebd., S. 3-5."))],
    );
    let out = dir.join("out.docx");
    let r = run(&["typography", s(&input), "-o", s(&out), "--json"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    let env = r.envelope();
    let res = &env["result"];
    assert_eq!(res["lang"], "de");
    assert_eq!(res["counts"]["abbreviations"], 1);
    assert_eq!(res["counts"]["abbrev_numbers"], 2); // body S. 12 + note S. 3
    assert_eq!(res["counts"]["ranges"], 2); // body + note
    assert_eq!(res["counts"]["spaced_dashes"], 1);
    assert_eq!(res["counts"]["units"], 1);
    assert_eq!(res["counts"]["ellipsis"], 1);
    assert_eq!(res["counts"]["percent_space"], 0);
    assert_eq!(res["total"], 8);
    assert_eq!(
        res["parts"],
        serde_json::json!(["word/document.xml", "word/footnotes.xml"])
    );
    let doc = part(&out, "word/document.xml").unwrap();
    assert!(
        doc.contains("<w:rPr><w:i/></w:rPr><w:t xml:space=\"preserve\">\u{202F}B. für 1990</w:t>"),
        "italic run keeps its formatting: {doc}"
    );
    assert!(doc.contains("\u{2013}1995 und S.\u{A0}12 \u{2013} mit 10\u{A0}km\u{2026}"));

    // Toggles: no ranges, no dashes, full NBSP in abbreviations.
    let out2 = dir.join("out2.docx");
    let r = run(&[
        "typography",
        s(&input),
        "-o",
        s(&out2),
        "--no-ranges",
        "--no-spaced-dashes",
        "--abbreviation-space",
        "nbsp",
        "--json",
    ]);
    assert_eq!(r.code, 0);
    let res = r.envelope()["result"].clone();
    assert_eq!(res["counts"]["ranges"], 0);
    assert_eq!(res["counts"]["spaced_dashes"], 0);
    assert_eq!(res["rules"]["ranges"], false);
    assert_eq!(res["rules"]["abbreviation_space"], "nbsp");
    let doc = part(&out2, "word/document.xml").unwrap();
    assert!(doc.contains("\u{A0}B."));
    assert!(doc.contains("-1995"));

    // Unsupported language is a usage error.
    let r = run(&[
        "typography",
        s(&input),
        "-o",
        s(&out2),
        "--lang",
        "fr",
        "--json",
    ]);
    assert_eq!(r.code, 64);
}

#[test]
fn typography_dry_run_writes_nothing() {
    let dir = scratch("typodry");
    let input = dir.join("in.docx");
    simple_docx(&input, "z. B. hier");
    let r = run(&["typography", s(&input), "--dry-run", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    let env = r.envelope();
    assert_eq!(env["result"]["total"], 1);
    assert_eq!(env["result"]["dry_run"], true);
    assert!(env["result"]["output"].is_null());
}

fn sanitize_fixture(path: &std::path::Path) {
    let body = r#"<w:p><w:commentRangeStart w:id="0"/><w:r><w:t xml:space="preserve">Alt </w:t></w:r><w:ins w:id="1" w:author="Erika"><w:r><w:t>neu</w:t></w:r></w:ins><w:del w:id="2" w:author="Erika"><w:r><w:delText>weg</w:delText></w:r></w:del><w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r></w:p>"#;
    write_docx(
        path,
        body,
        &[
            Extra {
                name: "word/comments.xml",
                xml: format!(
                    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:comments xmlns:w="{W_NS}"><w:comment w:id="0" w:author="Erika"><w:p><w:r><w:t>Hm?</w:t></w:r></w:p></w:comment></w:comments>"#
                ),
                content_type: Some(CT_COMMENTS),
                rel_type: Some(REL_COMMENTS),
            },
            Extra {
                name: "docProps/core.xml",
                xml: r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>Erika Muster</dc:creator><cp:lastModifiedBy>Erika Muster</cp:lastModifiedBy></cp:coreProperties>"#.into(),
                content_type: Some("application/vnd.openxmlformats-package.core-properties+xml"),
                rel_type: None,
            },
        ],
    );
}

#[test]
fn sanitize_all_round_trip_passes_check() {
    let dir = scratch("sanitize");
    let input = dir.join("in.docx");
    sanitize_fixture(&input);
    let out = dir.join("out.docx");
    let r = run(&["sanitize", s(&input), "-o", s(&out), "--all", "--json"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    let env = r.envelope();
    let res = &env["result"];
    assert_eq!(res["comments"]["removed"], 1);
    assert_eq!(res["comments"]["anchors_removed"], 3);
    assert_eq!(res["revisions"]["mode"], "accept");
    assert_eq!(res["revisions"]["insertions"], 1);
    assert_eq!(res["revisions"]["deletions"], 1);
    assert_eq!(
        res["metadata"]["removed"],
        serde_json::json!(["creator", "lastModifiedBy"])
    );
    assert!(res["rsids"]["attrs_removed"].is_number());
    assert_eq!(
        res["parts_removed"],
        serde_json::json!(["word/comments.xml"])
    );

    let doc = part(&out, "word/document.xml").unwrap();
    assert!(doc.contains("<w:t>neu</w:t>"));
    assert!(!doc.contains("weg") && !doc.contains("comment") && !doc.contains("w:ins"));
    assert!(part(&out, "word/comments.xml").is_none());
    let r = run(&["check", s(&out), "--json"]);
    assert_eq!(r.code, 0, "{}", r.stdout);

    // Reject restores the deleted text.
    let out2 = dir.join("out2.docx");
    let r = run(&[
        "sanitize",
        s(&input),
        "-o",
        s(&out2),
        "--revisions",
        "reject",
        "--json",
    ]);
    assert_eq!(r.code, 0);
    let res = r.envelope()["result"].clone();
    assert!(res["comments"].is_null());
    assert!(res["metadata"].is_null());
    let doc = part(&out2, "word/document.xml").unwrap();
    assert!(doc.contains("<w:t>weg</w:t>") && !doc.contains(">neu<"));
    assert!(doc.contains("commentReference"), "comments kept: {doc}");
    let r = run(&["check", s(&out2), "--json"]);
    assert_eq!(r.code, 0, "{}", r.stdout);
}

#[test]
fn sanitize_without_a_pass_is_usage() {
    let dir = scratch("sanitize0");
    let input = dir.join("in.docx");
    simple_docx(&input, "x");
    let r = run(&[
        "sanitize",
        s(&input),
        "-o",
        s(&dir.join("o.docx")),
        "--json",
    ]);
    assert_eq!(r.code, 64);
    assert_eq!(r.envelope()["error"]["code"], "usage");
}

#[test]
fn notes_check_reports_problems() {
    let dir = scratch("notes");
    let input = dir.join("in.docx");
    write_docx(
        &input,
        &format!(
            r#"<w:p><w:r><w:t>Satz.</w:t></w:r>{}{}<w:r><w:t xml:space="preserve"> Rest.[4]</w:t></w:r></w:p>"#,
            fref(1),
            fref(9)
        ),
        &[footnotes(&format!(
            "{}{}",
            note(1, "Eins"),
            note(2, "Zwei")
        ))],
    );
    let r = run(&["notes-check", s(&input), "--json"]);
    assert_eq!(r.code, 65, "{}", r.stdout);
    let env = r.envelope();
    assert_eq!(env["error"]["code"], "check_failed");
    let d = &env["error"]["detail"];
    assert_eq!(
        d["missing"],
        serde_json::json!([{"kind": "footnote", "id": 9}])
    );
    assert_eq!(
        d["unreferenced"],
        serde_json::json!([{"kind": "footnote", "id": 2}])
    );
    assert_eq!(d["unmatched_marker_count"], 1);
    assert_eq!(d["unmatched_markers"][0]["marker"], "[4]");
    assert_eq!(d["footnotes"], 2);
    assert_eq!(d["footnote_references"], 2);

    // `check` reports the missing note as a "notes" issue.
    let r = run(&["check", s(&input), "--json"]);
    assert_eq!(r.code, 65);
    let env = r.envelope();
    let issues = env["error"]["detail"]["issues"].as_array().unwrap();
    assert!(issues.iter().any(|i| i["check"] == "notes"), "{issues:?}");
}

#[test]
fn notes_check_clean_document_with_warnings() {
    let dir = scratch("notesok");
    let input = dir.join("in.docx");
    write_docx(
        &input,
        &format!(r#"<w:p><w:r><w:t>Satz.</w:t></w:r>{}</w:p>"#, fref(1)),
        &[footnotes(&format!(
            "{}{}",
            note(1, "Eins"),
            note(2, "Zwei")
        ))],
    );
    let r = run(&["notes-check", s(&input), "--json"]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    let env = r.envelope();
    assert_eq!(env["result"]["clean"], true);
    assert_eq!(env["warnings"].as_array().unwrap().len(), 1);
    let r = run(&["check", s(&input), "--json"]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    assert_eq!(r.envelope()["result"]["notes"]["unreferenced"][0]["id"], 2);
}

#[test]
fn pipeline_recipe_with_typography_and_sanitize() {
    let dir = scratch("recipe2");
    let input = dir.join("in.docx");
    sanitize_fixture(&input);
    let recipe = dir.join("r.json");
    std::fs::write(
        &recipe,
        r#"[{"op": "sanitize", "comments": true, "revisions": "accept", "metadata": true},
            {"op": "typography", "rules": {"ellipsis": false}, "abbreviation_space": "nbsp"}]"#,
    )
    .unwrap();
    let out = dir.join("out.docx");
    let r = run(&[
        "pipeline",
        s(&input),
        "-o",
        s(&out),
        "--recipe",
        s(&recipe),
        "--json",
    ]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    let env = r.envelope();
    let stages = env["result"]["stages"].as_array().unwrap();
    assert_eq!(stages[0]["result"]["revisions"]["insertions"], 1);
    assert_eq!(stages[1]["result"]["rules"]["ellipsis"], false);

    for (body, needle) in [
        (r#"[{"op": "sanitize"}]"#, "at least one"),
        (
            r#"[{"op": "sanitize", "revisions": "maybe"}]"#,
            "accept or reject",
        ),
        (r#"[{"op": "typography", "lang": "en"}]"#, "lang"),
        (
            r#"[{"op": "typography", "rules": {"kerning": true}}]"#,
            "unknown typography rule",
        ),
    ] {
        std::fs::write(&recipe, body).unwrap();
        let r = run(&[
            "pipeline",
            s(&input),
            "-o",
            s(&dir.join("o.docx")),
            "--recipe",
            s(&recipe),
            "--json",
        ]);
        assert_eq!(r.code, 67, "{body}");
        let msg = r.envelope()["error"]["message"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(msg.contains(needle), "{body}: {msg}");
    }
}

#[test]
fn version_lists_new_commands_and_rules() {
    let env = run(&["version", "--json"]).envelope();
    let res = &env["result"];
    for c in ["typography", "sanitize", "notes-check", "pipeline"] {
        assert!(
            res["commands"].as_array().unwrap().iter().any(|v| v == c),
            "{c}"
        );
    }
    assert!(res["pipeline_ops"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "sanitize"));
    assert_eq!(res["presets"], serde_json::json!(["akademie"]));
    assert_eq!(res["typography_rules"].as_array().unwrap().len(), 7);
}
