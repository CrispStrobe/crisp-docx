//! `crisp-docx` — cross-platform CLI for OOXML (.docx) surgery.
//!
//! Subcommands:
//!
//! - `clean` — strip rsid/paraId tracking attrs (Word "unreadable content"
//!   cure); optional textutil tag normalization.
//! - `notes-kind` — convert footnotes to endnotes or back.
//! - `inspect` — human-readable summary of a package.
//! - `apply-steps` — run text-anchored editing steps (the wordsteer /
//!   quds `office_steps` vocabulary) on the main story.
//! - `paragraphs` — print the main-story paragraph texts used for addressing.
//! - `pipeline` — several document-wide transformations in one pass
//!   (`--preset german` or a JSON `--recipe`), checked before saving.
//! - `typography` — German typesetting (no-break spaces, en dashes, …).
//! - `sanitize` — remove comments, resolve tracked changes, strip metadata.
//! - `notes-check` — footnote/endnote consistency.
//! - `version` — version, contract id and command list.
//!
//! Every subcommand accepts `--json`: the result is then printed as one
//! JSON envelope line (see [`contract`]) and the exit status is stable.

mod contract;
mod ops;
mod pipeline;

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand, ValueEnum};
use crisp_docx_core::{
    analyze_blueprint, apply_heading_inferences, apply_steps, infer_heading_levels,
    paragraph_texts, transplant_body, NotesKind, ParagraphFormat, QuoteStyle, RunFormat,
    SectionFormat, Step, StyleIndex, Target,
};
use serde_json::{json, Value};

use contract::{
    core_err, err_envelope, ok_envelope, p, CliError, Ctx, Phase, CONTRACT, DEFAULT_MAX_INPUT_MB,
    EXIT_DATAERR, EXIT_OK, EXIT_USAGE,
};

#[derive(Parser)]
#[command(name = "crisp-docx", about, version, long_about = None)]
struct Cli {
    /// Print one JSON envelope line on stdout instead of human text
    /// (contract `crisp-docx/1`). Writing commands then require an
    /// explicit output path that is not the input.
    #[arg(long, global = true)]
    json: bool,

    /// Replace an existing output file (only checked with --json; without
    /// --json the historical overwrite behaviour is kept).
    #[arg(long, global = true)]
    force: bool,

    /// Refuse inputs larger than this many MiB (compressed).
    #[arg(long, global = true, value_name = "MB", default_value_t = DEFAULT_MAX_INPUT_MB)]
    max_input_mb: u64,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Strip rsid/paraId tracking attrs from a docx.
    ///
    /// The most common cure for Word's "found unreadable content" recovery
    /// dialog. Tracking attrs reference revision sessions registered in
    /// settings.xml's <w:rsids>; when a body fragment lands in another
    /// document those refs go dangling and Word balks.
    Clean(CleanArgs),

    /// Convert a docx between footnotes and endnotes.
    NotesKind(NotesKindArgs),

    /// Unify all quotation marks to one national style (German / English /
    /// French / Swiss). Apostrophes are preserved.
    NormalizeQuotes(NormalizeQuotesArgs),

    /// Inject Word footnote references at every inline `[N]` marker.
    InjectFootnotes(InjectArgs),

    /// Transplant a source's body into a blueprint's package.
    Transplant(TransplantArgs),

    /// Strip cosmetic whole-paragraph bold from body paragraphs.
    StripParagraphBold(SingleFileArgs),

    /// Print blueprint metadata (page size, default font, styles, fn format).
    Analyze(SingleFileArgs),

    /// Detect heading levels from direct formatting; optionally apply.
    InferHeadings(InferHeadingsArgs),

    /// Print a human-readable summary of the package's parts.
    Inspect(InspectArgs),

    /// Validate a docx — XML parse, rsid/paraId consistency, rel targets,
    /// body structure, bookmark IDs, inline rIds. Exits 1 on failure
    /// (65 with --json).
    Check(SingleFileArgs),

    /// Apply editing steps from a JSON file (list of {"op": ...} objects).
    ///
    /// Ops: runFormat, paragraphFormat, replaceText, heading,
    /// paragraphInsert, paragraphDelete, sectionFormat, list, listClear. Targets are
    /// {"target": {"find": "text", "occurrence": 1}} or quds-style
    /// {"paragraph": N, "start": S, "end": E}. Lengths in points.
    ApplySteps(ApplyStepsArgs),

    /// Print main-story paragraph texts as a JSON array.
    Paragraphs(SingleFileArgs),

    /// Run several transformations in one pass (load once, save once),
    /// then a validity check. Use a named --preset or a JSON --recipe.
    ///
    /// Preset `german`: clean, infer-headings, strip-paragraph-bold,
    /// normalize-quotes (german); transplant into --blueprint when given.
    Pipeline(PipelineArgs),

    /// German typesetting (DIN 5008 / Duden): no-break spaces in
    /// abbreviations ("z. B."), before numbers ("S. 12", "§ 3") and units
    /// ("10 km", "5 %"), en dashes in numeric ranges ("1990–1995") and
    /// spaced dashes, "…" for "...". Run formatting is preserved; fields,
    /// hyperlinks and code are never touched.
    Typography(TypographyArgs),

    /// Remove comments, accept/reject tracked changes, strip personal
    /// metadata and rsids.
    Sanitize(SanitizeArgs),

    /// Check footnote/endnote consistency: references to missing notes,
    /// duplicate ids (issues); unreferenced, multiply referenced and empty
    /// notes, inline [N] markers left in the text (warnings).
    NotesCheck(InspectArgs),

    /// Print the version, the machine-contract id and the command list.
    Version,
}

/// Every subcommand name, as listed by `version`.
const COMMANDS: &[&str] = &[
    "clean",
    "notes-kind",
    "normalize-quotes",
    "inject-footnotes",
    "transplant",
    "strip-paragraph-bold",
    "analyze",
    "infer-headings",
    "inspect",
    "check",
    "apply-steps",
    "paragraphs",
    "pipeline",
    "typography",
    "sanitize",
    "notes-check",
    "version",
];

#[derive(clap::Args)]
struct PipelineArgs {
    /// Input .docx (never edited in place).
    input: PathBuf,
    /// Output .docx.
    #[arg(short, long, required_unless_present = "dry_run")]
    output: Option<PathBuf>,
    /// Named preset (`german`).
    #[arg(long, conflicts_with = "recipe", required_unless_present = "recipe")]
    preset: Option<String>,
    /// JSON recipe file (`-` reads stdin): a list of {"op": …} stages.
    #[arg(long, value_name = "FILE|-")]
    recipe: Option<PathBuf>,
    /// Blueprint .docx for the preset's final transplant stage.
    #[arg(long, requires = "preset")]
    blueprint: Option<PathBuf>,
    /// Run every stage and the check, but don't write the output.
    #[arg(long)]
    dry_run: bool,
}

#[derive(clap::Args)]
struct TypographyArgs {
    /// Input .docx.
    input: PathBuf,
    /// Output path. Defaults to editing the input in place (not with --json).
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Language rules to apply (only `de` for now).
    #[arg(long, default_value = "de", value_parser = ["de"])]
    lang: String,
    /// Space inside multi-part abbreviations: `narrow` (U+202F) or `nbsp` (U+00A0).
    #[arg(long, default_value = "narrow", value_parser = ["narrow", "nbsp"])]
    abbreviation_space: String,
    /// Don't touch "z. B.", "d. h.", … .
    #[arg(long)]
    no_abbreviations: bool,
    /// Don't touch "S. 12", "Nr. 5", "§ 3", … .
    #[arg(long)]
    no_abbrev_numbers: bool,
    /// Don't touch "10 km", "5 %", … .
    #[arg(long)]
    no_units: bool,
    /// Also insert the no-break space in "5%" → "5 %".
    #[arg(long)]
    percent_space: bool,
    /// Don't turn "1990-1995" into "1990–1995".
    #[arg(long)]
    no_ranges: bool,
    /// Don't turn " - " into " – ".
    #[arg(long)]
    no_spaced_dashes: bool,
    /// Don't turn "..." into "…".
    #[arg(long)]
    no_ellipsis: bool,
    /// Report what would change without writing.
    #[arg(long)]
    dry_run: bool,
}

#[derive(clap::Args)]
struct SanitizeArgs {
    /// Input .docx.
    input: PathBuf,
    /// Output path. Defaults to editing the input in place (not with --json).
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Remove comments and their anchors.
    #[arg(long)]
    comments: bool,
    /// Accept or reject all tracked changes.
    #[arg(long, value_parser = ["accept", "reject"])]
    revisions: Option<String>,
    /// Remove author/company/template metadata and people.xml.
    #[arg(long)]
    metadata: bool,
    /// Strip rsid/paraId tracking attributes.
    #[arg(long)]
    rsids: bool,
    /// Shorthand for --comments --revisions accept --metadata --rsids.
    #[arg(long)]
    all: bool,
    /// Report what would be removed without writing.
    #[arg(long)]
    dry_run: bool,
}

#[derive(clap::Args)]
struct ApplyStepsArgs {
    /// Input .docx.
    input: PathBuf,
    /// JSON file with a list of steps.
    steps: PathBuf,
    /// Output .docx (never edits the input in place).
    output: PathBuf,
}

#[derive(clap::Args)]
struct CleanArgs {
    /// Path to the input .docx file.
    input: PathBuf,
    /// Output path. Defaults to editing the input in place.
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Also rewrite Apple textutil's non-standard tags (w:sz-cs -> w:szCs).
    #[arg(long)]
    also_normalize_tags: bool,
    /// Don't write the result; just report what would change.
    #[arg(long)]
    dry_run: bool,
}

#[derive(clap::Args)]
struct NotesKindArgs {
    /// Path to the input .docx file.
    input: PathBuf,
    /// Output path. Defaults to editing the input in place.
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Convert to footnotes or endnotes.
    #[arg(long, value_enum)]
    to: NotesKindCli,
    /// If the document has footnotes and endnotes, convert too. Without this, it is
    /// left as it is.
    #[arg(long)]
    merge: bool,
}

#[derive(clap::Args)]
struct NormalizeQuotesArgs {
    /// Path to the input .docx file.
    input: PathBuf,
    /// Output path. Defaults to editing the input in place.
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Target quotation style.
    #[arg(long, value_enum)]
    style: QuoteStyleCli,
    /// Leave single quotation marks untouched (apostrophes are kept either
    /// way). Useful when only the double quotes are inconsistent.
    #[arg(long)]
    skip_singles: bool,
}

#[derive(clap::Args)]
struct InjectArgs {
    /// Path to the input .docx file.
    input: PathBuf,
    /// Output path. Defaults to editing the input in place.
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Path to a JSON file mapping note number (string) to note text.
    /// Example: `{"1": "first note", "2": "second note"}`.
    #[arg(long)]
    notes: PathBuf,
}

#[derive(clap::Args)]
struct TransplantArgs {
    /// Path to the blueprint .docx (provides formatting / page layout).
    blueprint: PathBuf,
    /// Path to the source .docx (provides body content).
    source: PathBuf,
    /// Output path for the transplanted result.
    #[arg(short, long)]
    output: PathBuf,
}

#[derive(clap::Args)]
struct SingleFileArgs {
    /// Path to the input .docx file.
    input: PathBuf,
    /// Output path. Defaults to editing input in place (or — for `analyze` —
    /// printing to stdout without writing).
    #[arg(short, long)]
    output: Option<PathBuf>,
}

#[derive(clap::Args)]
struct InferHeadingsArgs {
    /// Path to the input .docx file (e.g. the post-transplant document).
    input: PathBuf,
    /// Optional source docx — used to translate source styleIds to
    /// display names before classification.
    #[arg(long)]
    source: Option<PathBuf>,
    /// Optional blueprint docx — when provided, the inferred headings
    /// are *applied* (the input's pStyle refs get rewritten to the
    /// blueprint's matching heading styleId).
    #[arg(long)]
    apply_to_blueprint: Option<PathBuf>,
    /// Output path when `--apply-to-blueprint` is set. Defaults to
    /// editing the input in place.
    #[arg(short, long)]
    output: Option<PathBuf>,
}

#[derive(clap::Args)]
struct InspectArgs {
    /// Path to the input .docx file.
    input: PathBuf,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum NotesKindCli {
    Footnotes,
    Endnotes,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum QuoteStyleCli {
    /// `„…“` / `‚…‘` (Germany / Austria).
    German,
    /// `“…”` / `‘…’` (English).
    English,
    /// `« … »` / `‹ … ›` with narrow inner spacing (France).
    French,
    /// `«…»` / `‹…›` without inner spacing (Switzerland).
    Swiss,
    /// `»…«` / `›…‹` — inward German guillemets (book typography).
    #[value(alias = "inverse", alias = "german-books", alias = "reversed")]
    GermanGuillemets,
}

impl From<QuoteStyleCli> for QuoteStyle {
    fn from(s: QuoteStyleCli) -> Self {
        match s {
            QuoteStyleCli::German => QuoteStyle::German,
            QuoteStyleCli::English => QuoteStyle::English,
            QuoteStyleCli::French => QuoteStyle::French,
            QuoteStyleCli::Swiss => QuoteStyle::Swiss,
            QuoteStyleCli::GermanGuillemets => QuoteStyle::GermanGuillemets,
        }
    }
}

impl From<NotesKindCli> for NotesKind {
    fn from(k: NotesKindCli) -> Self {
        match k {
            NotesKindCli::Footnotes => NotesKind::Footnotes,
            NotesKindCli::Endnotes => NotesKind::Endnotes,
        }
    }
}

impl Cmd {
    fn name(&self) -> &'static str {
        match self {
            Cmd::Clean(_) => "clean",
            Cmd::NotesKind(_) => "notes-kind",
            Cmd::NormalizeQuotes(_) => "normalize-quotes",
            Cmd::InjectFootnotes(_) => "inject-footnotes",
            Cmd::Transplant(_) => "transplant",
            Cmd::StripParagraphBold(_) => "strip-paragraph-bold",
            Cmd::Analyze(_) => "analyze",
            Cmd::InferHeadings(_) => "infer-headings",
            Cmd::Inspect(_) => "inspect",
            Cmd::Check(_) => "check",
            Cmd::ApplySteps(_) => "apply-steps",
            Cmd::Paragraphs(_) => "paragraphs",
            Cmd::Pipeline(_) => "pipeline",
            Cmd::Typography(_) => "typography",
            Cmd::Sanitize(_) => "sanitize",
            Cmd::NotesCheck(_) => "notes-check",
            Cmd::Version => "version",
        }
    }
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .with_target(false)
        .init();
    std::process::exit(run(std::env::args_os().collect()));
}

/// Parse, dispatch, report. Returns the process exit status.
fn run(args: Vec<std::ffi::OsString>) -> i32 {
    let json_requested = args.iter().skip(1).any(|a| a == "--json");
    let cli = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(e) => {
            use clap::error::ErrorKind;
            if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) {
                let _ = e.print();
                return EXIT_OK;
            }
            if json_requested {
                let command = guess_command(&args);
                let err = CliError::usage(e.render().to_string().trim().to_string());
                println!("{}", err_envelope(&command, &err, &[]));
            } else {
                let _ = e.print();
            }
            return EXIT_USAGE;
        }
    };
    let command = cli.cmd.name();
    let mut ctx = Ctx {
        json: cli.json,
        force: cli.force,
        max_input_bytes: cli.max_input_mb.saturating_mul(1024 * 1024),
        warnings: Vec::new(),
    };
    let outcome = dispatch(cli.cmd, &mut ctx);
    if !ctx.json {
        for w in &ctx.warnings {
            eprintln!("warning: {w}");
        }
    }
    match outcome {
        Ok(Outcome::Done(result)) => {
            if ctx.json {
                println!("{}", ok_envelope(command, result, &ctx.warnings));
            }
            EXIT_OK
        }
        Ok(Outcome::CheckFailed(result)) => {
            if ctx.json {
                let n = result["issues"].as_array().map_or(0, Vec::len);
                let err =
                    CliError::new("check_failed", EXIT_DATAERR, format!("{n} issue(s) found"))
                        .with_detail(result);
                println!("{}", err_envelope(command, &err, &ctx.warnings));
                EXIT_DATAERR
            } else {
                // Historical exit status, matching Python's cmd_check.
                1
            }
        }
        Err(err) => {
            if ctx.json {
                println!("{}", err_envelope(command, &err, &ctx.warnings));
            } else {
                eprintln!("Error: {}", err.message);
            }
            err.exit
        }
    }
}

/// First positional argument — the subcommand, as far as we can tell.
fn guess_command(args: &[std::ffi::OsString]) -> String {
    let mut skip_next = false;
    for a in args.iter().skip(1) {
        let s = a.to_string_lossy();
        if skip_next {
            skip_next = false;
            continue;
        }
        if s == "--max-input-mb" {
            skip_next = true;
            continue;
        }
        if !s.starts_with('-') {
            return s.into_owned();
        }
    }
    String::new()
}

enum Outcome {
    Done(Value),
    /// `check` ran fine but found issues.
    CheckFailed(Value),
}

fn dispatch(cmd: Cmd, ctx: &mut Ctx) -> Result<Outcome, CliError> {
    let result = match cmd {
        Cmd::Clean(args) => cmd_clean(args, ctx)?,
        Cmd::NotesKind(args) => cmd_notes_kind(args, ctx)?,
        Cmd::NormalizeQuotes(args) => cmd_normalize_quotes(args, ctx)?,
        Cmd::InjectFootnotes(args) => cmd_inject_footnotes(args, ctx)?,
        Cmd::Transplant(args) => cmd_transplant(args, ctx)?,
        Cmd::StripParagraphBold(args) => cmd_strip_paragraph_bold(args, ctx)?,
        Cmd::Analyze(args) => cmd_analyze(args, ctx)?,
        Cmd::InferHeadings(args) => cmd_infer_headings(args, ctx)?,
        Cmd::Inspect(args) => cmd_inspect(args, ctx)?,
        Cmd::Check(args) => return cmd_check(args, ctx),
        Cmd::ApplySteps(args) => cmd_apply_steps(args, ctx)?,
        Cmd::Paragraphs(args) => cmd_paragraphs(args, ctx)?,
        Cmd::Pipeline(args) => cmd_pipeline(args, ctx)?,
        Cmd::Typography(args) => cmd_typography(args, ctx)?,
        Cmd::Sanitize(args) => cmd_sanitize(args, ctx)?,
        Cmd::NotesCheck(args) => return cmd_notes_check(args, ctx),
        Cmd::Version => cmd_version(ctx),
    };
    Ok(Outcome::Done(result))
}

/// Merge `{"input","output"}` into an op's result object.
fn with_io(mut result: Value, input: &Path, output: Option<&Path>) -> Value {
    if let Value::Object(map) = &mut result {
        map.insert("input".into(), p(input));
        map.insert("output".into(), output.map_or(Value::Null, p));
    }
    result
}

fn cmd_pipeline(args: PipelineArgs, ctx: &mut Ctx) -> Result<Value, CliError> {
    let stages = match (&args.preset, &args.recipe) {
        (Some(name), _) => pipeline::preset(name, args.blueprint.as_deref())?,
        (None, Some(path)) => {
            let raw = if path.as_os_str() == "-" {
                let mut s = String::new();
                std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map_err(|e| {
                    CliError::new(
                        "missing_input",
                        contract::EXIT_NOINPUT,
                        format!("reading recipe from stdin: {e}"),
                    )
                })?;
                s
            } else {
                std::fs::read_to_string(path).map_err(|e| {
                    CliError::new(
                        "missing_input",
                        contract::EXIT_NOINPUT,
                        format!("reading recipe {}: {e}", path.display()),
                    )
                })?
            };
            let doc: Value = serde_json::from_str(&raw)
                .map_err(|e| CliError::invalid_recipe(format!("recipe is not JSON: {e}")))?;
            pipeline::parse_recipe(&doc)?
        }
        (None, None) => return Err(CliError::usage("pass --preset or --recipe")),
    };
    let mut pkg = ctx.open(&args.input)?;
    // The pipeline never edits in place, with or without --json.
    let out = match &args.output {
        Some(out) if !args.dry_run => {
            let blueprints = pipeline::blueprints(&stages);
            let mut inputs: Vec<&Path> = vec![&args.input];
            inputs.extend(blueprints.iter().map(PathBuf::as_path));
            ctx.check_output(&inputs, out)?;
            Some(out.clone())
        }
        _ => None,
    };
    let before = ops::check(&pkg)?;
    let summaries = pipeline::run_stages(&mut pkg, &stages, ctx)?;
    let check = ops::check(&pkg)?;
    let introduced = ops::introduced_issues(&before, &check);
    let result = json!({
        "input": p(&args.input),
        "output": out.as_deref().map_or(Value::Null, p),
        "preset": args.preset,
        "dry_run": args.dry_run,
        "stages": summaries,
        "check": check,
    });
    for s in &summaries {
        ctx.say(format!(
            "{}: {}",
            s["op"].as_str().unwrap_or_default(),
            s["result"]
        ));
    }
    if !introduced.is_empty() {
        let mut err = CliError::new(
            "check_failed",
            EXIT_DATAERR,
            format!(
                "the pipeline result fails {} check(s) the input passed; not written",
                introduced.len()
            ),
        );
        err.detail = Some(json!({ "introduced": introduced, "pipeline": result }));
        return Err(err);
    }
    let remaining = check["issues"].as_array().map_or(0, Vec::len);
    if remaining > 0 {
        ctx.warn(format!(
            "{remaining} check issue(s) already present in the input remain"
        ));
    }
    ctx.say(format!(
        "check: {}",
        if remaining == 0 {
            "PASS"
        } else {
            "issues inherited from input"
        }
    ));
    match &out {
        Some(out) => {
            ctx.save(&pkg, out)?;
            ctx.say(format!("-> {}", out.display()));
        }
        None => ctx.say("not writing (--dry-run)"),
    }
    Ok(result)
}

/// Run a document-wide op, refuse to write when it introduced check
/// issues, then save (unless `dry_run`). Returns the op result with
/// `input` / `output` / `dry_run` added.
fn guarded_write(
    ctx: &mut Ctx,
    input: &Path,
    output: Option<&Path>,
    dry_run: bool,
    op: impl FnOnce(&mut crisp_docx_core::Package) -> Result<Value, CliError>,
) -> Result<Value, CliError> {
    let mut pkg = ctx.open(input)?;
    let out = if dry_run {
        None
    } else {
        Some(ctx.output_path(&[input], output)?)
    };
    let before = ops::check(&pkg)?;
    let mut result = op(&mut pkg)?;
    let after = ops::check(&pkg)?;
    let introduced = ops::introduced_issues(&before, &after);
    if !introduced.is_empty() {
        return Err(CliError::new(
            "check_failed",
            EXIT_DATAERR,
            format!(
                "the result fails {} check(s) the input passed; not written",
                introduced.len()
            ),
        )
        .with_detail(json!({ "introduced": introduced })));
    }
    result["dry_run"] = Value::Bool(dry_run);
    if let Some(out) = &out {
        ctx.save(&pkg, out)?;
    }
    Ok(with_io(result, input, out.as_deref()))
}

fn cmd_typography(args: TypographyArgs, ctx: &mut Ctx) -> Result<Value, CliError> {
    let opts = crisp_docx_core::TypographyOptions {
        abbreviations: !args.no_abbreviations,
        abbrev_numbers: !args.no_abbrev_numbers,
        units: !args.no_units,
        percent_space: args.percent_space,
        ranges: !args.no_ranges,
        spaced_dashes: !args.no_spaced_dashes,
        ellipsis: !args.no_ellipsis,
        narrow_abbreviation_space: args.abbreviation_space == "narrow",
    };
    let result = guarded_write(
        ctx,
        &args.input,
        args.output.as_deref(),
        args.dry_run,
        |pkg| ops::typography(pkg, &opts),
    )?;
    let counts = result["counts"]
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    ctx.say(format!(
        "typography (de): {} change(s) [{counts}] -> {}",
        result["total"],
        result["output"]
            .as_str()
            .unwrap_or("not written (--dry-run)")
    ));
    Ok(result)
}

fn cmd_sanitize(args: SanitizeArgs, ctx: &mut Ctx) -> Result<Value, CliError> {
    let revisions = if args.all && args.revisions.is_none() {
        Some(crisp_docx_core::RevisionMode::Accept)
    } else {
        args.revisions.as_deref().and_then(ops::parse_revision_mode)
    };
    let opts = crisp_docx_core::SanitizeOptions {
        comments: args.comments || args.all,
        revisions,
        metadata: args.metadata || args.all,
        rsids: args.rsids || args.all,
    };
    if opts == crisp_docx_core::SanitizeOptions::default() {
        return Err(CliError::usage(
            "choose at least one of --comments, --revisions accept|reject, --metadata, --rsids, --all",
        ));
    }
    let result = guarded_write(
        ctx,
        &args.input,
        args.output.as_deref(),
        args.dry_run,
        |pkg| ops::sanitize(pkg, &opts),
    )?;
    for key in ["comments", "revisions", "metadata", "rsids"] {
        if !result[key].is_null() {
            ctx.say(format!("{key}: {}", result[key]));
        }
    }
    ctx.say(format!(
        "-> {}",
        result["output"]
            .as_str()
            .unwrap_or("not written (--dry-run)")
    ));
    for kept in result["metadata"]["kept"].as_array().into_iter().flatten() {
        ctx.warn(format!(
            "not removed: {}",
            kept.as_str().unwrap_or_default()
        ));
    }
    Ok(result)
}

fn cmd_notes_check(args: InspectArgs, ctx: &mut Ctx) -> Result<Outcome, CliError> {
    let pkg = ctx.open(&args.input)?;
    let result = with_io(ops::notes(&pkg)?, &args.input, None);
    let notes = |k: &str| result[k].as_u64().unwrap_or(0);
    ctx.say(format!(
        "{}: {} footnote(s), {} endnote(s), {} footnote / {} endnote reference(s)",
        args.input.display(),
        notes("footnotes"),
        notes("endnotes"),
        notes("footnote_references"),
        notes("endnote_references"),
    ));
    for line in result["issues"].as_array().into_iter().flatten() {
        ctx.say(format!("  FAIL  {}", line.as_str().unwrap_or_default()));
    }
    for line in result["warnings"].as_array().into_iter().flatten() {
        ctx.say(format!("  WARN  {}", line.as_str().unwrap_or_default()));
        if ctx.json {
            ctx.warn(line.as_str().unwrap_or_default());
        }
    }
    if result["clean"] == true {
        ctx.say("Result: PASS");
        Ok(Outcome::Done(result))
    } else {
        ctx.say("Result: ISSUES FOUND");
        Ok(Outcome::CheckFailed(result))
    }
}

fn cmd_version(ctx: &Ctx) -> Value {
    let version = env!("CARGO_PKG_VERSION");
    ctx.say(format!("crisp-docx {version} (contract {CONTRACT})"));
    ctx.say(format!("commands: {}", COMMANDS.join(", ")));
    json!({
        "version": version,
        "contract": CONTRACT,
        "commands": COMMANDS,
        "pipeline_ops": pipeline::OPS,
        "presets": pipeline::PRESETS,
        "typography_rules": ops::TYPOGRAPHY_RULES,
    })
}

fn cmd_check(args: SingleFileArgs, ctx: &mut Ctx) -> Result<Outcome, CliError> {
    let pkg = ctx.open(&args.input)?;
    let result = with_io(ops::check(&pkg)?, &args.input, None);
    if ctx.json {
        for w in result["notes"]["warnings"].as_array().into_iter().flatten() {
            ctx.warn(w.as_str().unwrap_or_default());
        }
    }
    if !ctx.json {
        println!("Corruption/validity check: {}", args.input.display());
        println!("{}", "=".repeat(72));
        for line in result["ok"].as_array().into_iter().flatten() {
            println!("  OK    {}", line.as_str().unwrap_or_default());
        }
        for issue in result["issues"].as_array().into_iter().flatten() {
            println!("  FAIL  {}", issue["message"].as_str().unwrap_or_default());
        }
        println!();
    }
    let n = result["issues"].as_array().map_or(0, Vec::len);
    if n == 0 {
        ctx.say("Result: PASS — no issues found");
        Ok(Outcome::Done(result))
    } else {
        ctx.say(format!("Result: {n} ISSUE(S) FOUND"));
        Ok(Outcome::CheckFailed(result))
    }
}

fn cmd_clean(args: CleanArgs, ctx: &mut Ctx) -> Result<Value, CliError> {
    let mut pkg = ctx.open(&args.input)?;
    let out = if args.dry_run {
        None
    } else {
        Some(ctx.output_path(&[&args.input], args.output.as_deref())?)
    };
    let mut result = ops::clean(&mut pkg, args.also_normalize_tags)?;
    let rsid_removed = result["rsid_attrs_removed"].as_u64().unwrap_or(0);
    let renamed = result["tags_normalized"].as_u64().unwrap_or(0);
    result["dry_run"] = Value::Bool(args.dry_run);
    let Some(out) = out else {
        ctx.say(format!(
            "would strip {rsid_removed} rsid/paraId attrs{}; not writing (--dry-run)",
            if args.also_normalize_tags {
                format!(", normalize {renamed} non-standard tags")
            } else {
                String::new()
            },
        ));
        return Ok(with_io(result, &args.input, None));
    };
    ctx.save(&pkg, &out)?;
    ctx.say(format!(
        "stripped {rsid_removed} rsid/paraId attrs{} -> {}",
        if args.also_normalize_tags {
            format!(", normalized {renamed} non-standard tags")
        } else {
            String::new()
        },
        out.display(),
    ));
    Ok(with_io(result, &args.input, Some(&out)))
}

fn cmd_notes_kind(args: NotesKindArgs, ctx: &mut Ctx) -> Result<Value, CliError> {
    let mut pkg = ctx.open(&args.input)?;
    let out = ctx.output_path(&[&args.input], args.output.as_deref())?;
    let result = ops::notes_kind(&mut pkg, args.to.into(), args.merge)?;
    ctx.save(&pkg, &out)?;
    ctx.say(if result["left_both_kinds"] == true {
        format!(
            "nothing converted: the document has footnotes and endnotes; --merge makes all of \
             them {} -> {}",
            ops::notes_kind_name(args.to.into()),
            out.display()
        )
    } else {
        format!(
            "converted {} note reference(s) to {} -> {}",
            result["references_converted"],
            ops::notes_kind_name(args.to.into()),
            out.display()
        )
    });
    Ok(with_io(result, &args.input, Some(&out)))
}

fn cmd_normalize_quotes(args: NormalizeQuotesArgs, ctx: &mut Ctx) -> Result<Value, CliError> {
    let mut pkg = ctx.open(&args.input)?;
    let out = ctx.output_path(&[&args.input], args.output.as_deref())?;
    let result = ops::normalize_quotes(&mut pkg, args.style.into(), args.skip_singles)?;
    ctx.save(&pkg, &out)?;
    let parts: Vec<&str> = result["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    ctx.say(format!(
        "normalized {} quote mark(s) to {:?} across {} -> {}",
        result["quotes_normalized"],
        args.style,
        if parts.is_empty() {
            "no parts".to_string()
        } else {
            parts.join(", ")
        },
        out.display(),
    ));
    Ok(with_io(result, &args.input, Some(&out)))
}

/// Read and parse a `{"N": "text"}` notes file.
fn read_notes(path: &Path) -> Result<std::collections::BTreeMap<u32, String>, CliError> {
    let raw = std::fs::read_to_string(path).map_err(|e| {
        CliError::new(
            "missing_input",
            contract::EXIT_NOINPUT,
            format!("reading {}: {e}", path.display()),
        )
    })?;
    let value: Value = serde_json::from_str(&raw).map_err(|e| {
        CliError::new(
            "invalid_notes",
            contract::EXIT_PLAN,
            format!("parsing {} as JSON: {e}", path.display()),
        )
    })?;
    ops::parse_notes(&value).map_err(|m| CliError::new("invalid_notes", contract::EXIT_PLAN, m))
}

fn cmd_inject_footnotes(args: InjectArgs, ctx: &mut Ctx) -> Result<Value, CliError> {
    let notes = read_notes(&args.notes)?;
    let mut pkg = ctx.open(&args.input)?;
    let out = ctx.output_path(&[&args.input], args.output.as_deref())?;
    let result = ops::inject(&mut pkg, &notes, ctx)?;
    ctx.save(&pkg, &out)?;
    ctx.say(format!(
        "injected {} footnote references -> {}",
        result["footnotes_injected"],
        out.display()
    ));
    Ok(with_io(result, &args.input, Some(&out)))
}

fn cmd_transplant(args: TransplantArgs, ctx: &mut Ctx) -> Result<Value, CliError> {
    let mut bp = ctx.open(&args.blueprint)?;
    let src = ctx.open(&args.source)?;
    if ctx.json {
        ctx.check_output(&[&args.blueprint, &args.source], &args.output)?;
    }
    transplant_body(&mut bp, &src).map_err(|e| core_err(e, Phase::Op, None))?;
    ctx.save(&bp, &args.output)?;
    let paragraphs = paragraph_texts(&bp).map(|v| v.len()).unwrap_or(0);
    ctx.say(format!(
        "transplanted {} into {} -> {}",
        args.source.display(),
        args.blueprint.display(),
        args.output.display()
    ));
    Ok(json!({
        "blueprint": p(&args.blueprint),
        "source": p(&args.source),
        "output": p(&args.output),
        "paragraphs": paragraphs,
    }))
}

fn cmd_strip_paragraph_bold(args: SingleFileArgs, ctx: &mut Ctx) -> Result<Value, CliError> {
    let mut pkg = ctx.open(&args.input)?;
    let out = ctx.output_path(&[&args.input], args.output.as_deref())?;
    let result = ops::unbold(&mut pkg)?;
    ctx.save(&pkg, &out)?;
    ctx.say(format!(
        "unbolded {} paragraphs -> {}",
        result["paragraphs_unbolded"],
        out.display()
    ));
    Ok(with_io(result, &args.input, Some(&out)))
}

fn cmd_analyze(args: SingleFileArgs, ctx: &mut Ctx) -> Result<Value, CliError> {
    let pkg = ctx.open(&args.input)?;
    let s = analyze_blueprint(&pkg).map_err(|e| core_err(e, Phase::Op, Some(&args.input)))?;
    ctx.say(args.input.display());
    ctx.say(format!(
        "  default font: {} @ {} pt",
        s.default_font, s.default_font_size_pt
    ));
    ctx.say(format!("  sections: {}", s.sections.len()));
    for sec in &s.sections {
        match (sec.page_width_pt, sec.page_height_pt) {
            (Some(w), Some(h)) => ctx.say(format!(
                "    #{} {:.0}×{:.0} pt  L:{:?} R:{:?} T:{:?} B:{:?}",
                sec.index,
                w,
                h,
                sec.left_margin_pt,
                sec.right_margin_pt,
                sec.top_margin_pt,
                sec.bottom_margin_pt,
            )),
            _ => ctx.say(format!(
                "    #{} (no page geometry — Word defaults)",
                sec.index
            )),
        }
    }
    ctx.say(format!(
        "  styles: {} entries, {} body styles in use",
        s.styles.styles.len(),
        s.styles.body_para_style_names.len(),
    ));
    ctx.say(format!(
        "  footnote format: marker_rpr={}  separator={:?}",
        s.footnote_format.marker_rpr_xml.is_some(),
        s.footnote_format.separator,
    ));
    let sections: Vec<Value> = s
        .sections
        .iter()
        .map(|sec| {
            json!({
                "index": sec.index,
                "page_width_pt": sec.page_width_pt,
                "page_height_pt": sec.page_height_pt,
                "left_margin_pt": sec.left_margin_pt,
                "right_margin_pt": sec.right_margin_pt,
                "top_margin_pt": sec.top_margin_pt,
                "bottom_margin_pt": sec.bottom_margin_pt,
                "orientation": sec.orientation,
            })
        })
        .collect();
    Ok(json!({
        "input": p(&args.input),
        "default_font": s.default_font,
        "default_font_size_pt": s.default_font_size_pt,
        "sections": sections,
        "styles": s.styles.styles.len(),
        "body_styles_in_use": s.styles.body_para_style_names.iter().collect::<Vec<_>>(),
        "footnote_format": {
            "marker_rpr": s.footnote_format.marker_rpr_xml.is_some(),
            "separator": s.footnote_format.separator,
        },
    }))
}

fn cmd_infer_headings(args: InferHeadingsArgs, ctx: &mut Ctx) -> Result<Value, CliError> {
    let mut pkg = ctx.open(&args.input)?;
    let source_styles = match &args.source {
        Some(path) => {
            let src = ctx.open(path)?;
            Some(StyleIndex::from_package(&src).map_err(|e| core_err(e, Phase::Op, Some(path)))?)
        }
        None => None,
    };
    let inferences = infer_heading_levels(&pkg, source_styles.as_ref())
        .map_err(|e| core_err(e, Phase::Op, Some(&args.input)))?;
    ctx.say(format!(
        "inferred {} heading(s) from {}:",
        inferences.len(),
        args.input.display()
    ));
    for inf in &inferences {
        ctx.say(format!(
            "  para #{:4}  level {}  size {:.1}pt  {:?}",
            inf.paragraph_index, inf.heading_level, inf.effective_size_pt, inf.preview
        ));
    }
    let headings: Vec<Value> = inferences
        .iter()
        .map(|inf| {
            json!({
                "paragraph": inf.paragraph_index,
                "level": inf.heading_level,
                "size_pt": inf.effective_size_pt,
                "preview": inf.preview,
            })
        })
        .collect();
    let mut result = json!({
        "input": p(&args.input),
        "headings_inferred": inferences.len(),
        "headings": headings,
        "headings_applied": Value::Null,
        "output": Value::Null,
    });

    if let Some(bp_path) = &args.apply_to_blueprint {
        let bp = ctx.open(bp_path)?;
        let out = ctx.output_path(&[&args.input, bp_path], args.output.as_deref())?;
        let bp_idx =
            StyleIndex::from_package(&bp).map_err(|e| core_err(e, Phase::Op, Some(bp_path)))?;
        let n = apply_heading_inferences(&mut pkg, &inferences, &bp_idx)
            .map_err(|e| core_err(e, Phase::Op, Some(&args.input)))?;
        ctx.save(&pkg, &out)?;
        ctx.say(format!("applied {n} heading(s) -> {}", out.display()));
        result["headings_applied"] = json!(n);
        result["output"] = p(&out);
    }
    Ok(result)
}

fn cmd_inspect(args: InspectArgs, ctx: &mut Ctx) -> Result<Value, CliError> {
    let pkg = ctx.open(&args.input)?;
    ctx.say(format!(
        "{} -- {} parts",
        args.input.display(),
        pkg.parts().count()
    ));
    let mut parts = Vec::new();
    for (name, data) in pkg.parts() {
        ctx.say(format!("  {name:55}  {} bytes", data.len()));
        parts.push(json!({ "name": name, "bytes": data.len() }));
    }
    Ok(json!({
        "input": p(&args.input),
        "part_count": parts.len(),
        "parts": parts,
    }))
}

fn cmd_paragraphs(args: SingleFileArgs, ctx: &mut Ctx) -> Result<Value, CliError> {
    let pkg = ctx.open(&args.input)?;
    let texts = paragraph_texts(&pkg).map_err(|e| core_err(e, Phase::Op, Some(&args.input)))?;
    if !ctx.json {
        println!("{}", serde_json::to_string_pretty(&texts)?);
    }
    Ok(json!({
        "input": p(&args.input),
        "count": texts.len(),
        "paragraphs": texts,
    }))
}

fn cmd_apply_steps(args: ApplyStepsArgs, ctx: &mut Ctx) -> Result<Value, CliError> {
    let raw = std::fs::read_to_string(&args.steps).map_err(|e| {
        CliError::new(
            "missing_input",
            contract::EXIT_NOINPUT,
            format!("reading {}: {e}", args.steps.display()),
        )
    })?;
    let json: Value = serde_json::from_str(&raw)
        .map_err(|e| CliError::invalid_steps(format!("steps file is not JSON: {e}")))?;
    let list = json
        .as_array()
        .ok_or_else(|| CliError::invalid_steps("steps file must contain a JSON list"))?;
    let steps = list
        .iter()
        .enumerate()
        .map(|(i, v)| {
            parse_step(v).map_err(|m| CliError::invalid_steps(format!("step {}: {m}", i + 1)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut pkg = ctx.open(&args.input)?;
    if ctx.json {
        ctx.check_output(&[&args.input], &args.output)?;
    }
    let report = apply_steps(&mut pkg, &steps).map_err(|e| core_err(e, Phase::Steps, None))?;
    ctx.save(&pkg, &args.output)?;
    let resolved: Vec<Value> = report
        .resolved
        .iter()
        .map(|r| match r {
            Some((p, s, e)) => json!({"paragraph": p, "start": s, "end": e}),
            None => Value::Null,
        })
        .collect();
    if !ctx.json {
        println!("{}", json!({"ok": true, "resolved": resolved}));
    }
    Ok(json!({
        "input": p(&args.input),
        "output": p(&args.output),
        "steps": steps.len(),
        "resolved": resolved,
    }))
}

const KNOWN_KEYS: &[&str] = &[
    "op",
    "numbered",
    "target",
    "paragraph",
    "start",
    "end",
    "bold",
    "italic",
    "strike",
    "underline",
    "color",
    "highlight",
    "font",
    "size",
    "alignment",
    "before",
    "after",
    "lineSpacing",
    "left",
    "right",
    "firstLine",
    "hanging",
    "text",
    "level",
    "section",
    "top",
    "bottom",
    "width",
    "height",
];

fn parse_step(v: &Value) -> Result<Step, String> {
    let o = v.as_object().ok_or("step must be an object")?;
    for k in o.keys() {
        if !KNOWN_KEYS.contains(&k.as_str()) {
            return Err(format!("unknown field {k:?}"));
        }
    }
    let op = o
        .get("op")
        .and_then(|x| x.as_str())
        .ok_or("missing \"op\"")?;
    let f = |k: &str| o.get(k).and_then(|x| x.as_f64());
    let b = |k: &str| o.get(k).and_then(|x| x.as_bool());
    let st = |k: &str| o.get(k).and_then(|x| x.as_str()).map(str::to_string);
    let target = || -> Result<Target, String> {
        if let Some(t) = o.get("target") {
            let text = t
                .get("find")
                .and_then(|x| x.as_str())
                .ok_or("target.find missing")?;
            let occurrence = t.get("occurrence").and_then(|x| x.as_u64()).unwrap_or(1) as usize;
            if occurrence < 1 {
                return Err("occurrence is 1-based".into());
            }
            return Ok(Target::Find {
                text: text.to_string(),
                occurrence,
            });
        }
        let paragraph = o
            .get("paragraph")
            .and_then(|x| x.as_u64())
            .ok_or("need target or paragraph")?;
        let u = |k: &str| o.get(k).and_then(|x| x.as_u64()).map(|x| x as usize);
        Ok(Target::Index {
            paragraph: paragraph as usize,
            start: u("start"),
            end: u("end"),
        })
    };
    Ok(match op {
        "runFormat" => Step::RunFormat(
            target()?,
            RunFormat {
                bold: b("bold"),
                italic: b("italic"),
                strike: b("strike"),
                underline: st("underline"),
                color: st("color"),
                highlight: st("highlight"),
                font: st("font"),
                size: f("size"),
            },
        ),
        "paragraphFormat" => Step::ParagraphFormat(
            target()?,
            ParagraphFormat {
                alignment: st("alignment"),
                before: f("before"),
                after: f("after"),
                line_spacing: f("lineSpacing"),
                left: f("left"),
                right: f("right"),
                first_line: f("firstLine"),
                hanging: f("hanging"),
            },
        ),
        "replaceText" => Step::ReplaceText(target()?, st("text").ok_or("missing text")?),
        "heading" => Step::Heading(
            target()?,
            o.get("level")
                .and_then(|x| x.as_u64())
                .ok_or("missing level")? as u8,
        ),
        "paragraphInsert" => Step::ParagraphInsert(target()?, st("text").ok_or("missing text")?),
        "paragraphDelete" => Step::ParagraphDelete(target()?),
        "list" => Step::List(
            target()?,
            b("numbered").unwrap_or(false),
            o.get("level")
                .and_then(|x| x.as_u64())
                .unwrap_or(0)
                .min(255) as u8,
        ),
        "listClear" => Step::ListClear(target()?),
        "sectionFormat" => Step::SectionFormat(SectionFormat {
            section: o.get("section").and_then(|x| x.as_u64()).unwrap_or(0) as usize,
            top: f("top"),
            bottom: f("bottom"),
            left: f("left"),
            right: f("right"),
            width: f("width"),
            height: f("height"),
        }),
        other => return Err(format!("op {other:?} is not implemented by crisp-docx")),
    })
}
