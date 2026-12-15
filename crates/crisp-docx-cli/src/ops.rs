//! Operations on an in-memory package, shared by the single-purpose
//! subcommands and by `pipeline`. Each returns the JSON summary that ends
//! up in the envelope's `result` (or in a pipeline stage's `result`).

use std::collections::BTreeMap;

use crisp_docx_core::{
    check_package, convert_notes_kind, inject_footnotes, normalize_quotes_in_package,
    normalize_tags, strip_paragraph_bold, strip_rsids, NotesKind, Package, QuoteOptions,
    QuoteStyle,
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
pub fn notes_kind(pkg: &mut Package, to: NotesKind) -> Result<Value, CliError> {
    let from_ref: &[u8] = match to {
        NotesKind::Endnotes => b"<w:footnoteReference",
        _ => b"<w:endnoteReference",
    };
    let refs = pkg
        .get_part("word/document.xml")
        .map(|d| count_sub(d, from_ref))
        .unwrap_or(0);
    convert_notes_kind(pkg, to).map_err(op_err)?;
    Ok(json!({ "to": notes_kind_name(to), "references_converted": refs }))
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

/// `check` as JSON: `{clean, ok, issues:[{check,message}]}`.
pub fn check(pkg: &Package) -> Result<Value, CliError> {
    let report = check_package(pkg).map_err(op_err)?;
    let issues: Vec<Value> = report
        .findings
        .iter()
        .map(|f| json!({ "check": f.check, "message": f.message }))
        .collect();
    Ok(json!({
        "clean": report.is_clean(),
        "ok": report.ok,
        "issues": issues,
    }))
}
