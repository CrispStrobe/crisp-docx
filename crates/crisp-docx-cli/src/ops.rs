//! Operations on an in-memory package, shared by the single-purpose
//! subcommands and by `pipeline`. Each returns the JSON summary that ends
//! up in the envelope's `result` (or in a pipeline stage's `result`).

use std::collections::BTreeMap;

use crisp_docx_core::{
    check_notes, check_package, convert_notes_kind, has_both_note_kinds, inject_footnotes,
    merge_notes_kind, normalize_quotes_in_package, normalize_tags, sanitize as core_sanitize,
    strip_paragraph_bold, strip_rsids, typography_in_package, NoteId, NotesKind, Package,
    QuoteOptions, QuoteStyle, RevisionMode, SanitizeOptions, TypographyOptions,
};
use serde_json::{json, Value};

use crate::contract::{core_err, CliError, Ctx, Phase};

fn op_err(e: crisp_docx_core::Error) -> CliError {
    core_err(e, Phase::Op, None)
}

/// `clean`: strip rsid/paraId attributes, optionally normalise textutil tags.
pub fn clean(pkg: &mut Package, also_normalize_tags: bool) -> Result<Value, CliError> {
    let rsid = strip_rsids(pkg).map_err(op_err)?;
    let tags = if also_normalize_tags {
        normalize_tags(pkg).map_err(op_err)?
    } else {
        0
    };
    Ok(json!({
        "rsid_attrs_removed": rsid,
        "normalize_tags": also_normalize_tags,
        "tags_normalized": tags,
    }))
}

/// Name of a notes kind as used on the command line.
pub fn notes_kind_name(k: NotesKind) -> &'static str {
    match k {
        NotesKind::Footnotes => "footnotes",
        NotesKind::Endnotes => "endnotes",
        #[allow(unreachable_patterns)]
        _ => "unknown",
    }
}

/// `notes-kind`: convert footnotes ↔ endnotes.
/// With `merge`, also where the document has both.
pub fn notes_kind(pkg: &mut Package, to: NotesKind, merge: bool) -> Result<Value, CliError> {
    let from_ref: &[u8] = match to {
        NotesKind::Endnotes => b"<w:footnoteReference",
        _ => b"<w:endnoteReference",
    };
    let refs = |pkg: &Package| {
        pkg.get_part("word/document.xml")
            .map_or(0, |d| count_sub(d, from_ref))
    };
    let before = refs(pkg);
    if merge {
        merge_notes_kind(pkg, to).map_err(op_err)?;
    } else {
        convert_notes_kind(pkg, to).map_err(op_err)?;
    }
    Ok(json!({
        "to": notes_kind_name(to),
        "references_converted": before.saturating_sub(refs(pkg)),
        "left_both_kinds": !merge && has_both_note_kinds(pkg).map_err(op_err)?,
    }))
}

fn count_sub(hay: &[u8], needle: &[u8]) -> usize {
    hay.windows(needle.len()).filter(|w| *w == needle).count()
}

/// CLI name of a quote style.
pub fn quote_style_name(s: QuoteStyle) -> &'static str {
    match s {
        QuoteStyle::German => "german",
        QuoteStyle::English => "english",
        QuoteStyle::French => "french",
        QuoteStyle::Swiss => "swiss",
        QuoteStyle::GermanGuillemets => "german-guillemets",
    }
}

/// Parse a quote style name (CLI value names and aliases).
pub fn parse_quote_style(s: &str) -> Option<QuoteStyle> {
    Some(match s {
        "german" => QuoteStyle::German,
        "english" => QuoteStyle::English,
        "french" => QuoteStyle::French,
        "swiss" => QuoteStyle::Swiss,
        "german-guillemets" | "inverse" | "german-books" | "reversed" => {
            QuoteStyle::GermanGuillemets
        }
        _ => return None,
    })
}

/// `normalize-quotes`.
pub fn normalize_quotes(
    pkg: &mut Package,
    style: QuoteStyle,
    skip_singles: bool,
) -> Result<Value, CliError> {
    let report = normalize_quotes_in_package(
        pkg,
        style,
        QuoteOptions {
            singles: !skip_singles,
        },
    )
    .map_err(op_err)?;
    Ok(json!({
        "style": quote_style_name(style),
        "singles": !skip_singles,
        "quotes_normalized": report.changed,
        "parts": report.parts,
    }))
}

/// Turn a `{"N": "text"}` JSON object into a note map.
pub fn parse_notes(raw: &Value) -> Result<BTreeMap<u32, String>, String> {
    let obj = raw
        .as_object()
        .ok_or("notes must be a JSON object mapping note number to text")?;
    let mut notes = BTreeMap::new();
    for (k, v) in obj {
        let n: u32 = k
            .parse()
            .map_err(|_| format!("note key {k:?} is not a non-negative integer"))?;
        let text = v
            .as_str()
            .ok_or_else(|| format!("note {k:?} must be a string"))?;
        notes.insert(n, text.to_string());
    }
    Ok(notes)
}

/// `inject-footnotes`.
pub fn inject(
    pkg: &mut Package,
    notes: &BTreeMap<u32, String>,
    ctx: &mut Ctx,
) -> Result<Value, CliError> {
    let view: BTreeMap<u32, &str> = notes.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let report = inject_footnotes(pkg, &view).map_err(op_err)?;
    if !report.unused_ids.is_empty() {
        ctx.warn(format!(
            "notes provided but never cited in body: {:?}",
            report.unused_ids
        ));
    }
    if !report.unknown_ids.is_empty() {
        ctx.warn(format!(
            "body cites note IDs with no matching definition: {:?}",
            report.unknown_ids
        ));
    }
    Ok(json!({
        "footnotes_injected": report.inserted,
        "notes_provided": notes.len(),
        "unknown_ids": report.unknown_ids,
        "unused_ids": report.unused_ids,
    }))
}

/// `strip-paragraph-bold`.
pub fn unbold(pkg: &mut Package) -> Result<Value, CliError> {
    let n = strip_paragraph_bold(pkg).map_err(op_err)?;
    Ok(json!({ "paragraphs_unbolded": n }))
}

/// `check` as JSON: `{clean, ok, issues:[{check,message}], notes}`. The
/// seven package checks plus the note-consistency issues (check `notes`);
/// note warnings are listed under `notes.warnings`.
pub fn check(pkg: &Package) -> Result<Value, CliError> {
    let report = check_package(pkg).map_err(op_err)?;
    let mut issues: Vec<Value> = report
        .findings
        .iter()
        .map(|f| json!({ "check": f.check, "message": f.message }))
        .collect();
    let notes = check_notes(pkg).map_err(op_err)?;
    issues.extend(
        notes
            .issue_lines()
            .into_iter()
            .map(|m| json!({ "check": "notes", "message": m })),
    );
    Ok(json!({
        "clean": issues.is_empty(),
        "ok": report.ok,
        "issues": issues,
        "notes": notes_value(&notes),
    }))
}

fn note_ids(ids: &[NoteId]) -> Value {
    Value::Array(
        ids.iter()
            .map(|n| json!({ "kind": n.kind, "id": n.id }))
            .collect(),
    )
}

/// `notes-check` result object.
pub fn notes_value(r: &crisp_docx_core::NotesCheckReport) -> Value {
    json!({
        "clean": r.issue_count() == 0,
        "footnotes": r.footnotes,
        "endnotes": r.endnotes,
        "footnote_references": r.footnote_references,
        "endnote_references": r.endnote_references,
        "missing": note_ids(&r.missing),
        "duplicate_ids": note_ids(&r.duplicate_ids),
        "unreferenced": note_ids(&r.unreferenced),
        "multiply_referenced": note_ids(&r.multiply_referenced),
        "empty": note_ids(&r.empty),
        "unmatched_marker_count": r.unmatched_marker_count,
        "unmatched_markers": r.unmatched_markers.iter().map(|m| json!({
            "marker": m.marker,
            "paragraph": m.paragraph,
        })).collect::<Vec<_>>(),
        "issues": r.issue_lines(),
        "warnings": r.warning_lines(),
    })
}

/// `notes-check`.
pub fn notes(pkg: &Package) -> Result<Value, CliError> {
    Ok(notes_value(&check_notes(pkg).map_err(op_err)?))
}

/// Typography rule names (recipe `rules` keys, `version` listing).
pub const TYPOGRAPHY_RULES: &[&str] = &[
    "abbreviations",
    "abbrev_numbers",
    "units",
    "percent_space",
    "ranges",
    "spaced_dashes",
    "ellipsis",
];

/// Switch one typography rule by name.
pub fn set_typography_rule(o: &mut TypographyOptions, rule: &str, on: bool) -> Result<(), String> {
    match rule {
        "abbreviations" => o.abbreviations = on,
        "abbrev_numbers" => o.abbrev_numbers = on,
        "units" => o.units = on,
        "percent_space" => o.percent_space = on,
        "ranges" => o.ranges = on,
        "spaced_dashes" => o.spaced_dashes = on,
        "ellipsis" => o.ellipsis = on,
        other => {
            return Err(format!(
                "unknown typography rule {other:?} (known: {})",
                TYPOGRAPHY_RULES.join(", ")
            ))
        }
    }
    Ok(())
}

/// `typography` (German).
pub fn typography(pkg: &mut Package, opts: &TypographyOptions) -> Result<Value, CliError> {
    let r = typography_in_package(pkg, opts).map_err(op_err)?;
    Ok(json!({
        "lang": "de",
        "rules": {
            "abbreviations": opts.abbreviations,
            "abbrev_numbers": opts.abbrev_numbers,
            "units": opts.units,
            "percent_space": opts.percent_space,
            "ranges": opts.ranges,
            "spaced_dashes": opts.spaced_dashes,
            "ellipsis": opts.ellipsis,
            "abbreviation_space": if opts.narrow_abbreviation_space { "narrow" } else { "nbsp" },
        },
        "counts": {
            "abbreviations": r.abbreviations,
            "abbrev_numbers": r.abbrev_numbers,
            "units": r.units,
            "percent_space": r.percent_space,
            "ranges": r.ranges,
            "spaced_dashes": r.spaced_dashes,
            "ellipsis": r.ellipses,
        },
        "total": r.total(),
        "paragraphs_changed": r.paragraphs_changed,
        "parts": r.parts,
    }))
}

/// Parse `accept` / `reject`.
pub fn parse_revision_mode(s: &str) -> Option<RevisionMode> {
    match s {
        "accept" => Some(RevisionMode::Accept),
        "reject" => Some(RevisionMode::Reject),
        _ => None,
    }
}

/// `sanitize`.
pub fn sanitize(pkg: &mut Package, opts: &SanitizeOptions) -> Result<Value, CliError> {
    let r = core_sanitize(pkg, opts).map_err(op_err)?;
    let comments = opts.comments.then(|| {
        json!({
            "removed": r.comments_removed,
            "anchors_removed": r.comment_anchors_removed,
        })
    });
    let revisions = opts.revisions.map(|mode| {
        json!({
            "mode": match mode { RevisionMode::Accept => "accept", RevisionMode::Reject => "reject" },
            "insertions": r.insertions,
            "deletions": r.deletions,
            "moves": r.moves,
            "property_changes": r.property_changes,
            "paragraph_marks": r.paragraph_marks,
            "paragraphs_merged": r.paragraphs_merged,
            "rows_removed": r.rows_removed,
            "track_revisions_disabled": r.track_revisions_disabled,
        })
    });
    let metadata = opts
        .metadata
        .then(|| json!({ "removed": r.metadata_removed, "kept": r.kept }));
    let rsids = opts
        .rsids
        .then(|| json!({ "attrs_removed": r.rsid_attrs_removed }));
    Ok(json!({
        "comments": comments,
        "revisions": revisions,
        "metadata": metadata,
        "rsids": rsids,
        "parts_removed": r.parts_removed,
    }))
}

/// Check issues present in `after` but not in `before` (by message).
pub fn introduced_issues(before: &Value, after: &Value) -> Vec<Value> {
    let old: Vec<&str> = before["issues"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| i["message"].as_str())
        .collect();
    after["issues"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| !i["message"].as_str().is_some_and(|m| old.contains(&m)))
        .cloned()
        .collect()
}
