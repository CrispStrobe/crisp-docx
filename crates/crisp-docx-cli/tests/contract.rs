//! The `--json` machine contract: envelope shape, error codes, exit codes
//! and the output-path rules.

mod common;

use common::*;

#[test]
fn version_lists_contract_and_commands() {
    let r = run(&["version", "--json"]);
    assert_eq!(r.code, 0);
    let env = r.envelope();
    assert_eq!(env["ok"], true);
    assert_eq!(env["contract"], "crisp-docx/1");
    assert_eq!(env["command"], "version");
    assert_eq!(env["result"]["contract"], "crisp-docx/1");
    assert_eq!(env["result"]["version"], env!("CARGO_PKG_VERSION"));
    let cmds: Vec<&str> = env["result"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    for c in ["clean", "check", "apply-steps", "version"] {
        assert!(cmds.contains(&c), "{c} missing from {cmds:?}");
    }
}

#[test]
fn clean_json_envelope_and_counts() {
    let dir = scratch("clean");
    let input = dir.join("in.docx");
    let out = dir.join("out.docx");
    simple_docx(&input, "Hallo");
    let r = run(&["clean", s(&input), "-o", s(&out), "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let env = r.envelope();
    assert_eq!(env["ok"], true);
    assert_eq!(env["command"], "clean");
    assert_eq!(env["result"]["rsid_attrs_removed"], 1);
    assert_eq!(env["result"]["output"], s(&out));
    assert!(env["warnings"].as_array().unwrap().is_empty());
    assert!(out.exists());
}

#[test]
fn json_requires_an_output_path() {
    let dir = scratch("noout");
    let input = dir.join("in.docx");
    simple_docx(&input, "Hallo");
    let before = std::fs::read(&input).unwrap();
    let r = run(&["--json", "clean", s(&input)]);
    assert_eq!(r.code, 64);
    let env = r.envelope();
    assert_eq!(env["ok"], false);
    assert_eq!(env["error"]["code"], "output_required");
    assert_eq!(std::fs::read(&input).unwrap(), before, "input untouched");
}

#[test]
fn json_refuses_existing_output_without_force() {
    let dir = scratch("exists");
    let input = dir.join("in.docx");
    let out = dir.join("out.docx");
    simple_docx(&input, "Hallo");
    std::fs::write(&out, b"keep me").unwrap();
    let r = run(&["strip-paragraph-bold", s(&input), "-o", s(&out), "--json"]);
    assert_eq!(r.code, 73);
    assert_eq!(r.envelope()["error"]["code"], "output_exists");
    assert_eq!(std::fs::read(&out).unwrap(), b"keep me");

    let r = run(&[
        "strip-paragraph-bold",
        s(&input),
        "-o",
        s(&out),
        "--json",
        "--force",
    ]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    assert_ne!(std::fs::read(&out).unwrap(), b"keep me");
}

#[test]
fn json_never_overwrites_the_input_even_with_force() {
    let dir = scratch("same");
    let input = dir.join("in.docx");
    simple_docx(&input, "Hallo");
    let before = std::fs::read(&input).unwrap();
    let r = run(&["clean", s(&input), "-o", s(&input), "--json", "--force"]);
    assert_eq!(r.code, 73);
    assert_eq!(r.envelope()["error"]["code"], "output_is_input");
    assert_eq!(std::fs::read(&input).unwrap(), before);
}

#[test]
fn missing_input_is_66() {
    let dir = scratch("missing");
    let r = run(&["check", s(&dir.join("nope.docx")), "--json"]);
    assert_eq!(r.code, 66);
    let env = r.envelope();
    assert_eq!(env["error"]["code"], "missing_input");
    assert_eq!(env["command"], "check");
}

#[test]
fn not_a_docx_is_65() {
    let dir = scratch("notdocx");
    let input = dir.join("notes.docx");
    std::fs::write(&input, b"plain text, not a zip").unwrap();
    let r = run(&["check", s(&input), "--json"]);
    assert_eq!(r.code, 65);
    assert_eq!(r.envelope()["error"]["code"], "not_docx");
}

#[test]
fn truncated_zip_is_corrupt_package() {
    let dir = scratch("corrupt");
    let good = dir.join("good.docx");
    simple_docx(&good, "Hallo");
    let bytes = std::fs::read(&good).unwrap();
    let bad = dir.join("bad.docx");
    std::fs::write(&bad, &bytes[..bytes.len() / 2]).unwrap();
    let r = run(&["inspect", s(&bad), "--json"]);
    assert_eq!(r.code, 65);
    assert_eq!(r.envelope()["error"]["code"], "corrupt_package");
}

#[test]
fn usage_error_is_64_with_envelope() {
    let r = run(&["clean", "--json", "--no-such-flag"]);
    assert_eq!(r.code, 64);
    let env = r.envelope();
    assert_eq!(env["ok"], false);
    assert_eq!(env["error"]["code"], "usage");
    assert_eq!(env["command"], "clean");
}

#[test]
fn usage_error_without_json_is_64() {
    let r = run(&["clean"]);
    assert_eq!(r.code, 64);
    assert!(r.stdout.is_empty());
}

#[test]
fn limit_exceeded_is_75() {
    let dir = scratch("limit");
    let input = dir.join("in.docx");
    simple_docx(&input, "Hallo");
    let r = run(&["check", s(&input), "--json", "--max-input-mb", "0"]);
    assert_eq!(r.code, 75);
    let env = r.envelope();
    assert_eq!(env["error"]["code"], "limit_exceeded");
    assert_eq!(env["error"]["detail"]["limit"], "input_bytes");
}

#[test]
fn check_clean_document_passes() {
    let dir = scratch("checkok");
    let input = dir.join("in.docx");
    write_docx(&input, r#"<w:p><w:r><w:t>Hallo</w:t></w:r></w:p>"#, &[]);
    let r = run(&["check", s(&input), "--json"]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    let env = r.envelope();
    assert_eq!(env["result"]["clean"], true);
    assert!(env["result"]["issues"].as_array().unwrap().is_empty());
}

#[test]
fn check_failure_is_check_failed_with_structured_issues() {
    let dir = scratch("checkfail");
    let input = dir.join("in.docx");
    // Duplicate bookmark ids → check 6 fails.
    write_docx(
        &input,
        r#"<w:p><w:bookmarkStart w:id="1" w:name="a"/><w:bookmarkEnd w:id="1"/><w:bookmarkStart w:id="1" w:name="b"/><w:bookmarkEnd w:id="1"/><w:r><w:t>x</w:t></w:r></w:p>"#,
        &[],
    );
    let r = run(&["check", s(&input), "--json"]);
    assert_eq!(r.code, 65);
    let env = r.envelope();
    assert_eq!(env["error"]["code"], "check_failed");
    let issues = env["error"]["detail"]["issues"].as_array().unwrap();
    assert!(!issues.is_empty());
    assert_eq!(issues[0]["check"], "bookmark_ids");
    assert!(issues[0]["message"].as_str().unwrap().contains('1'));

    // Without --json: the historical human report and exit status 1.
    let r = run(&["check", s(&input)]);
    assert_eq!(r.code, 1);
    assert!(r.stdout.contains("FAIL"));
    assert!(r.stdout.contains("ISSUE(S) FOUND"));
}

#[test]
fn invalid_steps_is_67() {
    let dir = scratch("steps");
    let input = dir.join("in.docx");
    simple_docx(&input, "Hallo Welt");
    let steps = dir.join("steps.json");
    std::fs::write(&steps, r#"[{"op": "explode"}]"#).unwrap();
    let out = dir.join("out.docx");
    let r = run(&["apply-steps", s(&input), s(&steps), s(&out), "--json"]);
    assert_eq!(r.code, 67);
    assert_eq!(r.envelope()["error"]["code"], "invalid_steps");

    std::fs::write(
        &steps,
        r#"[{"op": "runFormat", "target": {"find": "absent"}, "bold": true}]"#,
    )
    .unwrap();
    let r = run(&["apply-steps", s(&input), s(&steps), s(&out), "--json"]);
    assert_eq!(r.code, 67);
    assert_eq!(r.envelope()["error"]["code"], "step_failed");
    assert!(!out.exists());

    std::fs::write(
        &steps,
        r#"[{"op": "runFormat", "target": {"find": "Welt"}, "bold": true}]"#,
    )
    .unwrap();
    let r = run(&["apply-steps", s(&input), s(&steps), s(&out), "--json"]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    let env = r.envelope();
    assert_eq!(env["result"]["steps"], 1);
    assert_eq!(env["result"]["resolved"][0]["paragraph"], 0);
}

#[test]
fn human_output_is_unchanged() {
    let dir = scratch("human");
    let input = dir.join("in.docx");
    let out = dir.join("out.docx");
    simple_docx(&input, "Hallo");
    let r = run(&["clean", s(&input), "-o", s(&out)]);
    assert_eq!(r.code, 0);
    assert_eq!(
        r.stdout.trim(),
        format!("stripped 1 rsid/paraId attrs -> {}", out.display())
    );
    // Legacy human mode: no -o edits in place, an existing -o is replaced.
    let r = run(&["clean", s(&input), "-o", s(&out)]);
    assert_eq!(r.code, 0);
    let r = run(&["clean", s(&input)]);
    assert_eq!(r.code, 0);
}

#[test]
fn inject_footnotes_reports_counts_and_warnings() {
    let dir = scratch("inject");
    let input = dir.join("in.docx");
    simple_docx(&input, "Satz eins.[1] Satz zwei.[2]");
    let notes = dir.join("notes.json");
    std::fs::write(&notes, r#"{"1": "Erste *Anmerkung*.", "3": "unused"}"#).unwrap();
    let out = dir.join("out.docx");
    let r = run(&[
        "inject-footnotes",
        s(&input),
        "--notes",
        s(&notes),
        "-o",
        s(&out),
        "--json",
    ]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    let env = r.envelope();
    assert_eq!(env["result"]["footnotes_injected"], 1);
    assert_eq!(env["result"]["unused_ids"], serde_json::json!([3]));
    assert!(env["result"]["unknown_ids"].is_array());
    assert!(env["warnings"][0].as_str().unwrap().contains("never cited"));

    std::fs::write(&notes, r#"{"x": "bad key"}"#).unwrap();
    let r = run(&[
        "inject-footnotes",
        s(&input),
        "--notes",
        s(&notes),
        "-o",
        s(&dir.join("o2.docx")),
        "--json",
    ]);
    assert_eq!(r.code, 67);
    assert_eq!(r.envelope()["error"]["code"], "invalid_notes");
}
