//! `pipeline`: presets, recipes, the final check and its failure modes.

mod common;

use common::*;

const LONG: &str = "Dies ist ein ganz normaler Absatz mit genug Text, damit er nicht als Überschrift gilt, und er sagt \"Hallo\" zur Welt, z. B. 1990-1995...";

/// A document that looks like an RTF→docx conversion: a bold 16pt
/// heading without a style, whole-paragraph bold body text, straight
/// quotes and rsid attributes.
fn akademie_fixture(path: &std::path::Path) {
    let body = format!(
        r#"<w:p w:rsidR="00112233"><w:r><w:rPr><w:b/><w:sz w:val="32"/></w:rPr><w:t>Einleitung</w:t></w:r></w:p><w:p w:rsidR="00112233"><w:r w:rsidR="00445566"><w:rPr><w:b/><w:sz w:val="24"/></w:rPr><w:t xml:space="preserve">{LONG}</w:t></w:r></w:p><w:p><w:r><w:rPr><w:sz w:val="24"/></w:rPr><w:t xml:space="preserve">{LONG}</w:t></w:r></w:p>"#
    );
    write_docx(path, &body, &[]);
}

#[test]
fn akademie_preset_end_to_end() {
    let dir = scratch("akademie");
    let input = dir.join("in.docx");
    let out = dir.join("out.docx");
    akademie_fixture(&input);
    let before = std::fs::read(&input).unwrap();

    let r = run(&[
        "pipeline",
        s(&input),
        "-o",
        s(&out),
        "--preset",
        "akademie",
        "--json",
    ]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    let env = r.envelope();
    assert_eq!(env["ok"], true);
    assert_eq!(env["command"], "pipeline");
    let res = &env["result"];
    assert_eq!(res["preset"], "akademie");
    let ops: Vec<&str> = res["stages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["op"].as_str().unwrap())
        .collect();
    assert_eq!(
        &ops[..4],
        &[
            "clean",
            "infer-headings",
            "strip-paragraph-bold",
            "normalize-quotes"
        ]
    );
    assert_eq!(
        ops,
        [
            "clean",
            "infer-headings",
            "strip-paragraph-bold",
            "normalize-quotes",
            "typography"
        ]
    );
    let stage = |op: &str| {
        res["stages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["op"] == op)
            .unwrap()["result"]
            .clone()
    };
    assert_eq!(stage("clean")["rsid_attrs_removed"], 3);
    assert_eq!(stage("infer-headings")["headings_applied"], 1);
    assert_eq!(stage("strip-paragraph-bold")["paragraphs_unbolded"], 1);
    assert_eq!(stage("normalize-quotes")["quotes_normalized"], 4);
    // Two body paragraphs, each with one abbreviation, range and ellipsis.
    let typo = stage("typography");
    assert_eq!(typo["counts"]["abbreviations"], 2);
    assert_eq!(typo["counts"]["ranges"], 2);
    assert_eq!(typo["counts"]["ellipsis"], 2);
    assert_eq!(typo["total"], 6);
    assert_eq!(res["check"]["clean"], true);

    // The input is untouched; the output carries the changes.
    assert_eq!(std::fs::read(&input).unwrap(), before);
    let doc = part(&out, "word/document.xml").unwrap();
    assert!(doc.contains(r#"<w:pStyle w:val="Heading1"/>"#), "{doc}");
    assert!(!doc.contains("<w:b/>"), "{doc}");
    assert!(!doc.contains("rsidR"));
    assert!(doc.contains("\u{201E}Hallo\u{201C}"));
    assert!(
        doc.contains("z.\u{202F}B. 1990\u{2013}1995\u{2026}"),
        "{doc}"
    );
    let styles = part(&out, "word/styles.xml").unwrap();
    assert!(styles.contains(r#"w:styleId="Heading1""#));

    // The output passes check on its own.
    let r = run(&["check", s(&out), "--json"]);
    assert_eq!(r.code, 0, "{}", r.stdout);
}

#[test]
fn pipeline_human_mode_reports_stages() {
    let dir = scratch("human");
    let input = dir.join("in.docx");
    akademie_fixture(&input);
    let r = run(&["pipeline", s(&input), "--preset", "akademie", "--dry-run"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("clean: "));
    assert!(r.stdout.contains("check: PASS"));
    assert!(r.stdout.contains("--dry-run"));
}

#[test]
fn recipe_from_file_with_notes() {
    let dir = scratch("recipe");
    let input = dir.join("in.docx");
    simple_docx(&input, "Ein Satz.[1] Noch einer.[2]");
    let recipe = dir.join("recipe.json");
    std::fs::write(
        &recipe,
        r#"{"stages": [
            {"op": "clean"},
            {"op": "inject-footnotes", "notes": {"1": "Erste.", "2": "Zweite."}},
            {"op": "notes-kind", "to": "endnotes"}
        ]}"#,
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
    assert_eq!(stages[1]["result"]["footnotes_injected"], 2);
    assert_eq!(stages[2]["result"]["to"], "endnotes");
    assert_eq!(stages[2]["result"]["references_converted"], 2);
    assert!(part(&out, "word/endnotes.xml").is_some());
}

#[test]
fn invalid_recipe_is_67() {
    let dir = scratch("badrecipe");
    let input = dir.join("in.docx");
    simple_docx(&input, "x");
    let recipe = dir.join("recipe.json");
    for (body, needle) in [
        (r#"[{"op": "format-everything"}]"#, "unknown op"),
        (r#"[{"op": "clean", "colour": "red"}]"#, "unknown field"),
        (r#"[{"op": "normalize-quotes"}]"#, "style"),
        (r#"[]"#, "no stages"),
        (r#"not json"#, "not JSON"),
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
        assert_eq!(r.code, 67, "{body}: {}", r.stdout);
        let env = r.envelope();
        assert_eq!(env["error"]["code"], "invalid_recipe");
        assert!(
            env["error"]["message"].as_str().unwrap().contains(needle),
            "{body}: {}",
            env["error"]["message"]
        );
    }
    let r = run(&[
        "pipeline",
        s(&input),
        "-o",
        s(&dir.join("o.docx")),
        "--preset",
        "nope",
        "--json",
    ]);
    assert_eq!(r.code, 67);
    assert_eq!(r.envelope()["error"]["code"], "invalid_recipe");
}

#[test]
fn too_many_stages_is_75() {
    let dir = scratch("stages");
    let input = dir.join("in.docx");
    simple_docx(&input, "x");
    let recipe = dir.join("recipe.json");
    let many = vec![r#"{"op":"clean"}"#; 40].join(",");
    std::fs::write(&recipe, format!("[{many}]")).unwrap();
    let r = run(&[
        "pipeline",
        s(&input),
        "-o",
        s(&dir.join("o.docx")),
        "--recipe",
        s(&recipe),
        "--json",
    ]);
    assert_eq!(r.code, 75);
    assert_eq!(r.envelope()["error"]["code"], "limit_exceeded");
}

#[test]
fn pipeline_refuses_existing_output_even_without_json() {
    let dir = scratch("exists");
    let input = dir.join("in.docx");
    let out = dir.join("out.docx");
    simple_docx(&input, "x");
    std::fs::write(&out, b"keep").unwrap();
    let r = run(&["pipeline", s(&input), "-o", s(&out), "--preset", "akademie"]);
    assert_eq!(r.code, 73);
    assert_eq!(std::fs::read(&out).unwrap(), b"keep");
    let r = run(&[
        "pipeline",
        s(&input),
        "-o",
        s(&input),
        "--preset",
        "akademie",
        "--force",
    ]);
    assert_eq!(r.code, 73, "output == input is refused even with --force");
}

#[test]
fn stage_failure_names_the_stage() {
    let dir = scratch("stagefail");
    let input = dir.join("in.docx");
    simple_docx(&input, "x");
    let recipe = dir.join("recipe.json");
    std::fs::write(
        &recipe,
        r#"[{"op": "clean"}, {"op": "transplant", "blueprint": "does-not-exist.docx"}]"#,
    )
    .unwrap();
    let out = dir.join("o.docx");
    let r = run(&[
        "pipeline",
        s(&input),
        "-o",
        s(&out),
        "--recipe",
        s(&recipe),
        "--json",
    ]);
    assert_eq!(r.code, 66);
    let env = r.envelope();
    assert_eq!(env["error"]["code"], "missing_input");
    assert_eq!(env["error"]["detail"]["stage"], 2);
    assert_eq!(env["error"]["detail"]["op"], "transplant");
    assert!(!out.exists());
}

#[test]
fn preset_with_blueprint_transplants_last() {
    let dir = scratch("blueprint");
    let input = dir.join("in.docx");
    akademie_fixture(&input);
    let bp = dir.join("bp.docx");
    write_docx(&bp, r#"<w:p><w:r><w:t>Vorlage</w:t></w:r></w:p>"#, &[]);
    let out = dir.join("out.docx");
    let r = run(&[
        "pipeline",
        s(&input),
        "-o",
        s(&out),
        "--preset",
        "akademie",
        "--blueprint",
        s(&bp),
        "--json",
    ]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    let env = r.envelope();
    let stages = env["result"]["stages"].as_array().unwrap();
    assert_eq!(stages.last().unwrap()["op"], "transplant");
    let doc = part(&out, "word/document.xml").unwrap();
    assert!(doc.contains("Einleitung"));
    assert!(!doc.contains("Vorlage"));
}
