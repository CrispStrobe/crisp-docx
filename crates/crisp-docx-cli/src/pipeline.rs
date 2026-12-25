//! `pipeline`: run several transformations on one in-memory package —
//! load once, save once — followed by a mandatory validity check.
//!
//! A recipe is a JSON list of stages (or `{"stages": [...]}`), each an
//! object with an `"op"` and that op's options:
//!
//! ```json
//! [
//!   {"op": "clean", "normalize_tags": true},
//!   {"op": "infer-headings"},
//!   {"op": "strip-paragraph-bold"},
//!   {"op": "normalize-quotes", "style": "german", "skip_singles": false},
//!   {"op": "inject-footnotes", "notes": {"1": "Text"}},
//!   {"op": "notes-kind", "to": "endnotes"},
//!   {"op": "typography", "lang": "de", "rules": {"ranges": false}},
//!   {"op": "sanitize", "comments": true, "revisions": "accept", "metadata": true, "rsids": true},
//!   {"op": "transplant", "blueprint": "house-style.docx"},
//!   {"op": "check"}
//! ]
//! ```
//!
//! This is deliberately *not* a general edit vocabulary — targeted edits
//! go through `apply-steps`; the pipeline only chains the document-wide
//! publishing transformations.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crisp_docx_core::{
    apply_headings_in_place, infer_heading_levels, transplant_body, NotesKind, Package, QuoteStyle,
    SanitizeOptions, TypographyOptions,
};
use serde_json::{json, Map, Value};

use crate::contract::{core_err, CliError, Ctx, Phase, EXIT_LIMIT};
use crate::ops;

/// Most stages a recipe may have.
pub const MAX_STAGES: usize = 32;

/// Named presets, as listed by `version`.
pub const PRESETS: &[&str] = &["german"];

/// Every op a recipe may use, as listed by `version`.
pub const OPS: &[&str] = &[
    "clean",
    "infer-headings",
    "strip-paragraph-bold",
    "normalize-quotes",
    "inject-footnotes",
    "notes-kind",
    "typography",
    "sanitize",
    "transplant",
    "check",
];

/// One pipeline stage.
#[derive(Debug, Clone)]
pub enum Stage {
    Clean {
        normalize_tags: bool,
    },
    InferHeadings,
    StripParagraphBold,
    NormalizeQuotes {
        style: QuoteStyle,
        skip_singles: bool,
    },
    InjectFootnotes {
        notes: BTreeMap<u32, String>,
    },
    NotesKind {
        to: NotesKind,
        merge: bool,
    },
    Typography {
        opts: TypographyOptions,
    },
    Sanitize {
        opts: SanitizeOptions,
    },
    Transplant {
        blueprint: PathBuf,
    },
    Check,
}

impl Stage {
    pub fn op(&self) -> &'static str {
        match self {
            Stage::Clean { .. } => "clean",
            Stage::InferHeadings => "infer-headings",
            Stage::StripParagraphBold => "strip-paragraph-bold",
            Stage::NormalizeQuotes { .. } => "normalize-quotes",
            Stage::InjectFootnotes { .. } => "inject-footnotes",
            Stage::NotesKind { .. } => "notes-kind",
            Stage::Typography { .. } => "typography",
            Stage::Sanitize { .. } => "sanitize",
            Stage::Transplant { .. } => "transplant",
            Stage::Check => "check",
        }
    }
}

/// Expand a named preset.
pub fn preset(name: &str, blueprint: Option<&Path>) -> Result<Vec<Stage>, CliError> {
    match name {
        "german" => {
            let mut stages = vec![
                Stage::Clean {
                    normalize_tags: true,
                },
                Stage::InferHeadings,
                Stage::StripParagraphBold,
                Stage::NormalizeQuotes {
                    style: QuoteStyle::German,
                    skip_singles: false,
                },
                Stage::Typography {
                    opts: TypographyOptions::default(),
                },
            ];
            if let Some(bp) = blueprint {
                stages.push(Stage::Transplant {
                    blueprint: bp.to_path_buf(),
                });
            }
            Ok(stages)
        }
        other => Err(CliError::invalid_recipe(format!(
            "unknown preset {other:?} (known: {})",
            PRESETS.join(", ")
        ))),
    }
}

/// Parse a recipe document.
pub fn parse_recipe(doc: &Value) -> Result<Vec<Stage>, CliError> {
    let list = match doc {
        Value::Array(a) => a,
        Value::Object(o) => o
            .get("stages")
            .and_then(Value::as_array)
            .ok_or_else(|| CliError::invalid_recipe("recipe object needs a \"stages\" list"))?,
        _ => {
            return Err(CliError::invalid_recipe(
                "recipe must be a list of stages or {\"stages\": [...]}",
            ))
        }
    };
    if list.is_empty() {
        return Err(CliError::invalid_recipe("recipe has no stages"));
    }
    if list.len() > MAX_STAGES {
        return Err(CliError::new(
            "limit_exceeded",
            EXIT_LIMIT,
            format!("recipe has {} stages (limit {MAX_STAGES})", list.len()),
        )
        .with_detail(json!({"limit": "stages", "max": MAX_STAGES, "actual": list.len()})));
    }
    list.iter()
        .enumerate()
        .map(|(i, v)| {
            parse_stage(v).map_err(|m| CliError::invalid_recipe(format!("stage {}: {m}", i + 1)))
        })
        .collect()
}

fn parse_stage(v: &Value) -> Result<Stage, String> {
    let o = v.as_object().ok_or("stage must be an object")?;
    let op = o
        .get("op")
        .and_then(Value::as_str)
        .ok_or("missing \"op\"")?;
    let allowed: &[&str] = match op {
        "clean" => &["normalize_tags"],
        "infer-headings" | "strip-paragraph-bold" | "check" => &[],
        "normalize-quotes" => &["style", "skip_singles"],
        "inject-footnotes" => &["notes", "notes_file"],
        "notes-kind" => &["to", "merge"],
        "typography" => &["lang", "rules", "abbreviation_space"],
        "sanitize" => &["comments", "revisions", "metadata", "rsids"],
        "transplant" => &["blueprint"],
        other => return Err(format!("unknown op {other:?} (known: {})", OPS.join(", "))),
    };
    check_keys(o, allowed)?;
    let flag = |k: &str| -> Result<Option<bool>, String> {
        match o.get(k) {
            None => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(_) => Err(format!("{k:?} must be true or false")),
        }
    };
    let string = |k: &str| -> Result<Option<&str>, String> {
        match o.get(k) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.as_str())),
            Some(_) => Err(format!("{k:?} must be a string")),
        }
    };
    Ok(match op {
        "clean" => Stage::Clean {
            normalize_tags: flag("normalize_tags")?.unwrap_or(false),
        },
        "infer-headings" => Stage::InferHeadings,
        "strip-paragraph-bold" => Stage::StripParagraphBold,
        "check" => Stage::Check,
        "normalize-quotes" => {
            let name = string("style")?.ok_or("normalize-quotes needs \"style\"")?;
            Stage::NormalizeQuotes {
                style: ops::parse_quote_style(name)
                    .ok_or_else(|| format!("unknown quote style {name:?}"))?,
                skip_singles: flag("skip_singles")?.unwrap_or(false),
            }
        }
        "inject-footnotes" => {
            let notes = match (o.get("notes"), string("notes_file")?) {
                (Some(n), None) => ops::parse_notes(n)?,
                (None, Some(path)) => {
                    let raw = std::fs::read_to_string(path)
                        .map_err(|e| format!("reading notes_file {path:?}: {e}"))?;
                    let value: Value = serde_json::from_str(&raw)
                        .map_err(|e| format!("notes_file {path:?} is not JSON: {e}"))?;
                    ops::parse_notes(&value)?
                }
                _ => {
                    return Err(
                        "inject-footnotes needs exactly one of \"notes\" or \"notes_file\"".into(),
                    )
                }
            };
            Stage::InjectFootnotes { notes }
        }
        "notes-kind" => Stage::NotesKind {
            to: match string("to")?.ok_or("notes-kind needs \"to\"")? {
                "footnotes" => NotesKind::Footnotes,
                "endnotes" => NotesKind::Endnotes,
                other => {
                    return Err(format!(
                        "\"to\" must be footnotes or endnotes, not {other:?}"
                    ))
                }
            },
            merge: flag("merge")?.unwrap_or(false),
        },
        "typography" => {
            let lang = string("lang")?.unwrap_or("de");
            if lang != "de" {
                return Err(format!(
                    "typography supports lang \"de\" only, not {lang:?}"
                ));
            }
            let mut opts = TypographyOptions::default();
            if let Some(rules) = o.get("rules") {
                let rules = rules
                    .as_object()
                    .ok_or("\"rules\" must be an object of rule: true|false")?;
                for (rule, on) in rules {
                    let on = on
                        .as_bool()
                        .ok_or_else(|| format!("rule {rule:?} must be true or false"))?;
                    ops::set_typography_rule(&mut opts, rule, on)?;
                }
            }
            match string("abbreviation_space")? {
                None | Some("narrow") => {}
                Some("nbsp") => opts.narrow_abbreviation_space = false,
                Some(other) => {
                    return Err(format!(
                        "abbreviation_space must be narrow or nbsp, not {other:?}"
                    ))
                }
            }
            Stage::Typography { opts }
        }
        "sanitize" => {
            let revisions = match string("revisions")? {
                None => None,
                Some(m) => Some(
                    ops::parse_revision_mode(m)
                        .ok_or_else(|| format!("revisions must be accept or reject, not {m:?}"))?,
                ),
            };
            let opts = SanitizeOptions {
                comments: flag("comments")?.unwrap_or(false),
                revisions,
                metadata: flag("metadata")?.unwrap_or(false),
                rsids: flag("rsids")?.unwrap_or(false),
            };
            if opts == SanitizeOptions::default() {
                return Err(
                    "sanitize needs at least one of comments, revisions, metadata, rsids".into(),
                );
            }
            Stage::Sanitize { opts }
        }
        "transplant" => Stage::Transplant {
            blueprint: PathBuf::from(string("blueprint")?.ok_or("transplant needs \"blueprint\"")?),
        },
        _ => unreachable!("op validated above"),
    })
}

fn check_keys(o: &Map<String, Value>, allowed: &[&str]) -> Result<(), String> {
    for k in o.keys() {
        if k != "op" && !allowed.contains(&k.as_str()) {
            return Err(format!("unknown field {k:?}"));
        }
    }
    Ok(())
}

/// Blueprint paths a list of stages reads (so the output can't clobber them).
pub fn blueprints(stages: &[Stage]) -> Vec<PathBuf> {
    stages
        .iter()
        .filter_map(|s| match s {
            Stage::Transplant { blueprint } => Some(blueprint.clone()),
            _ => None,
        })
        .collect()
}

/// Run the stages on `pkg` in order. Returns one `{"op","result"}` summary
/// per stage.
pub fn run_stages(
    pkg: &mut Package,
    stages: &[Stage],
    ctx: &mut Ctx,
) -> Result<Vec<Value>, CliError> {
    let mut summaries = Vec::with_capacity(stages.len());
    for (i, stage) in stages.iter().enumerate() {
        let result = run_stage(pkg, stage, ctx).map_err(|mut e| {
            let detail = json!({ "stage": i + 1, "op": stage.op() });
            e.message = format!("stage {} ({}): {}", i + 1, stage.op(), e.message);
            e.detail = Some(match e.detail.take() {
                Some(Value::Object(mut m)) => {
                    m.insert("stage".into(), json!(i + 1));
                    m.insert("op".into(), json!(stage.op()));
                    Value::Object(m)
                }
                _ => detail,
            });
            e
        })?;
        summaries.push(json!({ "op": stage.op(), "result": result }));
    }
    Ok(summaries)
}

fn run_stage(pkg: &mut Package, stage: &Stage, ctx: &mut Ctx) -> Result<Value, CliError> {
    match stage {
        Stage::Clean { normalize_tags } => ops::clean(pkg, *normalize_tags),
        Stage::InferHeadings => infer_headings(pkg, ctx),
        Stage::StripParagraphBold => ops::unbold(pkg),
        Stage::NormalizeQuotes {
            style,
            skip_singles,
        } => ops::normalize_quotes(pkg, *style, *skip_singles),
        Stage::InjectFootnotes { notes } => ops::inject(pkg, notes, ctx),
        Stage::NotesKind { to, merge } => ops::notes_kind(pkg, *to, *merge),
        Stage::Typography { opts } => ops::typography(pkg, opts),
        Stage::Sanitize { opts } => ops::sanitize(pkg, opts),
        Stage::Transplant { blueprint } => {
            let mut bp = ctx.open(blueprint)?;
            transplant_body(&mut bp, pkg).map_err(|e| core_err(e, Phase::Op, None))?;
            *pkg = bp;
            Ok(json!({ "blueprint": blueprint.display().to_string() }))
        }
        Stage::Check => {
            let c = ops::check(pkg)?;
            Ok(json!({
                "clean": c["clean"],
                "issues": c["issues"],
            }))
        }
    }
}

/// Infer headings from direct formatting and apply Word's built-in
/// heading styles to the document itself.
fn infer_headings(pkg: &mut Package, ctx: &mut Ctx) -> Result<Value, CliError> {
    let inferences = infer_heading_levels(pkg, None).map_err(|e| core_err(e, Phase::Op, None))?;
    if !inferences.is_empty() && pkg.get_part("word/styles.xml").is_none() {
        ctx.warn("infer-headings: the document has no word/styles.xml; headings not applied");
        return Ok(json!({
            "headings_inferred": inferences.len(),
            "headings_applied": 0,
            "skipped_in_tables": 0,
            "headings": [],
        }));
    }
    let report =
        apply_headings_in_place(pkg, &inferences).map_err(|e| core_err(e, Phase::Op, None))?;
    if report.skipped_mismatch > 0 {
        ctx.warn(format!(
            "infer-headings: {} inferred heading(s) could not be matched to a paragraph",
            report.skipped_mismatch
        ));
    }
    let headings: Vec<Value> = inferences
        .iter()
        .map(|inf| {
            json!({
                "paragraph": inf.paragraph_index,
                "level": inf.heading_level,
                "preview": inf.preview,
            })
        })
        .collect();
    Ok(json!({
        "headings_inferred": inferences.len(),
        "headings_applied": report.applied,
        "skipped_in_tables": report.skipped_in_tables,
        "headings": headings,
    }))
}
