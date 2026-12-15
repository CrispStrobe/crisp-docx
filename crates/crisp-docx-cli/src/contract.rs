//! The machine contract (`--json`): one JSON envelope line on stdout,
//! stable error codes and exit codes.
//!
//! ```text
//! {"ok":true,"contract":"crisp-docx/1","command":"clean","result":{…},"warnings":[…]}
//! {"ok":false,"contract":"crisp-docx/1","command":"clean","error":{"code":"not_docx","message":"…","detail":{…}}}
//! ```
//!
//! Exit codes follow `sysexits.h` and are the same with and without
//! `--json` (the only exception: a failed `check` without `--json` keeps
//! its historical exit status 1).

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crisp_docx_core::{Error as CoreError, Package};
use serde_json::{json, Value};

/// Contract identifier carried by every envelope.
pub const CONTRACT: &str = "crisp-docx/1";

/// Success.
pub const EXIT_OK: i32 = 0;
/// Command-line usage error.
pub const EXIT_USAGE: i32 = 64;
/// Input is not a docx, or is corrupt.
pub const EXIT_DATAERR: i32 = 65;
/// Input file missing or unreadable.
pub const EXIT_NOINPUT: i32 = 66;
/// Internal error.
pub const EXIT_SOFTWARE: i32 = 70;
/// Output refused or could not be created.
pub const EXIT_CANTCREAT: i32 = 73;
/// A size / count limit was exceeded.
pub const EXIT_LIMIT: i32 = 75;
/// Invalid steps file, recipe or preset.
pub const EXIT_PLAN: i32 = 67;

/// Default cap on the compressed input size (MiB); `--max-input-mb`.
pub const DEFAULT_MAX_INPUT_MB: u64 = 100;
/// Cap on the total uncompressed size of all parts (zip-bomb guard).
pub const MAX_UNPACKED_BYTES: u64 = 1024 * 1024 * 1024;
/// Cap on the number of zip entries.
pub const MAX_ENTRIES: usize = 20_000;

/// A failure with a stable code and exit status.
#[derive(Debug)]
pub struct CliError {
    /// snake_case error code (`not_docx`, `output_exists`, …).
    pub code: &'static str,
    /// Process exit status.
    pub exit: i32,
    /// Human-readable message.
    pub message: String,
    /// Optional structured detail.
    pub detail: Option<Value>,
}

impl CliError {
    pub fn new(code: &'static str, exit: i32, message: impl Into<String>) -> Self {
        CliError {
            code,
            exit,
            message: message.into(),
            detail: None,
        }
    }
    pub fn with_detail(mut self, detail: Value) -> Self {
        self.detail = Some(detail);
        self
    }
    pub fn usage(message: impl Into<String>) -> Self {
        Self::new("usage", EXIT_USAGE, message)
    }
    pub fn invalid_steps(message: impl Into<String>) -> Self {
        Self::new("invalid_steps", EXIT_PLAN, message)
    }
    pub fn invalid_recipe(message: impl Into<String>) -> Self {
        Self::new("invalid_recipe", EXIT_PLAN, message)
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new("internal", EXIT_SOFTWARE, message)
    }
}

impl From<serde_json::Error> for CliError {
    fn from(e: serde_json::Error) -> Self {
        CliError::internal(format!("JSON serialisation: {e}"))
    }
}

/// Where a core error happened — decides how it is classified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Opening an input package.
    Open,
    /// Running an operation on an in-memory package.
    Op,
    /// Running editing steps (resolution failures are plan errors).
    Steps,
    /// Writing the output package.
    Save,
}

/// Map a core error to a contract error.
pub fn core_err(e: CoreError, phase: Phase, path: Option<&Path>) -> CliError {
    let shown = path.map(|p| p.display().to_string()).unwrap_or_default();
    let detail = path.map(|p| json!({ "path": p.display().to_string() }));
    let mut err = match (&e, phase) {
        (_, Phase::Save) => CliError::new(
            "output_write_failed",
            EXIT_CANTCREAT,
            format!("writing {shown}: {e}"),
        ),
        (CoreError::Io { source, .. }, Phase::Open) => {
            if source.kind() == std::io::ErrorKind::NotFound {
                CliError::new(
                    "missing_input",
                    EXIT_NOINPUT,
                    format!("input not found: {shown}"),
                )
            } else {
                CliError::new(
                    "missing_input",
                    EXIT_NOINPUT,
                    format!("cannot read {shown}: {e}"),
                )
            }
        }
        (CoreError::Zip(_), _) | (CoreError::InvalidPackage { .. }, _) => {
            if path.is_some_and(looks_like_zip) {
                CliError::new(
                    "corrupt_package",
                    EXIT_DATAERR,
                    format!("{shown} is a damaged package: {e}"),
                )
            } else {
                CliError::new(
                    "not_docx",
                    EXIT_DATAERR,
                    format!("{shown} is not a .docx package: {e}"),
                )
            }
        }
        (CoreError::XmlParse { .. }, _) => CliError::new(
            "corrupt_package",
            EXIT_DATAERR,
            format!("{}{e}", prefix(&shown)),
        ),
        (CoreError::Step(_), Phase::Steps) => {
            CliError::new("step_failed", EXIT_PLAN, e.to_string())
        }
        (CoreError::Step(_), _) => CliError::new(
            "corrupt_package",
            EXIT_DATAERR,
            format!("{}{e}", prefix(&shown)),
        ),
        _ => CliError::internal(format!("{}{e}", prefix(&shown))),
    };
    err.detail = detail;
    err
}

fn prefix(shown: &str) -> String {
    if shown.is_empty() {
        String::new()
    } else {
        format!("{shown}: ")
    }
}

fn looks_like_zip(path: &Path) -> bool {
    let mut magic = [0u8; 4];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && magic == *b"PK\x03\x04"
}

/// Per-invocation settings shared by every command.
pub struct Ctx {
    /// `--json`: emit the envelope instead of human text.
    pub json: bool,
    /// `--force`: allow replacing an existing output file.
    pub force: bool,
    /// Compressed input size cap in bytes.
    pub max_input_bytes: u64,
    /// Warnings collected for the envelope.
    pub warnings: Vec<String>,
}

impl Ctx {
    /// Print a human line (suppressed with `--json`).
    pub fn say(&self, line: impl std::fmt::Display) {
        if !self.json {
            println!("{line}");
        }
    }

    /// Record a warning. It goes into the envelope with `--json`; in human
    /// mode all warnings are printed to stderr once the command finished.
    pub fn warn(&mut self, message: impl Into<String>) {
        self.warnings.push(message.into());
    }

    /// Open an input package, enforcing the size limits and classifying
    /// failures (`missing_input`, `not_docx`, `corrupt_package`,
    /// `limit_exceeded`).
    pub fn open(&self, path: &Path) -> Result<Package, CliError> {
        let meta = fs::metadata(path).map_err(|e| {
            let msg = if e.kind() == std::io::ErrorKind::NotFound {
                format!("input not found: {}", path.display())
            } else {
                format!("cannot read {}: {e}", path.display())
            };
            CliError::new("missing_input", EXIT_NOINPUT, msg)
                .with_detail(json!({ "path": path.display().to_string() }))
        })?;
        if !meta.is_file() {
            return Err(CliError::new(
                "missing_input",
                EXIT_NOINPUT,
                format!("input is not a file: {}", path.display()),
            )
            .with_detail(json!({ "path": path.display().to_string() })));
        }
        if meta.len() > self.max_input_bytes {
            return Err(CliError::new(
                "limit_exceeded",
                EXIT_LIMIT,
                format!(
                    "{} is {} bytes; the limit is {} bytes (--max-input-mb)",
                    path.display(),
                    meta.len(),
                    self.max_input_bytes
                ),
            )
            .with_detail(json!({
                "path": path.display().to_string(),
                "limit": "input_bytes",
                "max": self.max_input_bytes,
                "actual": meta.len(),
            })));
        }
        check_unpacked(path)?;
        let pkg = Package::open(path).map_err(|e| core_err(e, Phase::Open, Some(path)))?;
        if pkg.get_part("word/document.xml").is_none() {
            return Err(CliError::new(
                "not_docx",
                EXIT_DATAERR,
                format!(
                    "{} has no word/document.xml (not a Word document)",
                    path.display()
                ),
            )
            .with_detail(json!({ "path": path.display().to_string() })));
        }
        Ok(pkg)
    }

    /// Decide where a writing command writes.
    ///
    /// Human mode keeps the historical behaviour (no `-o` edits the input
    /// in place). With `--json` the contract applies: an output path is
    /// required, it must not be the input, and an existing file is only
    /// replaced with `--force`.
    pub fn output_path(
        &self,
        inputs: &[&Path],
        output: Option<&Path>,
    ) -> Result<PathBuf, CliError> {
        let Some(out) = output else {
            if self.json {
                return Err(CliError::new(
                    "output_required",
                    EXIT_USAGE,
                    "an output path (-o/--output) is required with --json; the input is never edited in place",
                ));
            }
            return Ok(inputs[0].to_path_buf());
        };
        if self.json {
            self.check_output(inputs, out)?;
        }
        Ok(out.to_path_buf())
    }

    /// The contract checks for an explicit output path.
    pub fn check_output(&self, inputs: &[&Path], out: &Path) -> Result<(), CliError> {
        if !out.exists() {
            return Ok(());
        }
        let canon_out = fs::canonicalize(out).ok();
        for input in inputs {
            if canon_out.is_some() && fs::canonicalize(input).ok() == canon_out {
                return Err(CliError::new(
                    "output_is_input",
                    EXIT_CANTCREAT,
                    format!("refusing to overwrite the input {}", input.display()),
                )
                .with_detail(json!({ "path": out.display().to_string() })));
            }
        }
        if !self.force {
            return Err(CliError::new(
                "output_exists",
                EXIT_CANTCREAT,
                format!("{} exists; pass --force to replace it", out.display()),
            )
            .with_detail(json!({ "path": out.display().to_string() })));
        }
        Ok(())
    }

    /// Save a package, classifying failures as `output_write_failed`.
    pub fn save(&self, pkg: &Package, out: &Path) -> Result<(), CliError> {
        pkg.save(out)
            .map_err(|e| core_err(e, Phase::Save, Some(out)))
    }
}

/// Zip-bomb guard: total uncompressed size and entry count.
fn check_unpacked(path: &Path) -> Result<(), CliError> {
    let Ok(f) = fs::File::open(path) else {
        return Ok(()); // Package::open reports it.
    };
    let Ok(mut zip) = zip::ZipArchive::new(f) else {
        return Ok(()); // Package::open classifies it.
    };
    if zip.len() > MAX_ENTRIES {
        return Err(CliError::new(
            "limit_exceeded",
            EXIT_LIMIT,
            format!(
                "{} has {} zip entries (limit {MAX_ENTRIES})",
                path.display(),
                zip.len()
            ),
        )
        .with_detail(json!({"limit": "entries", "max": MAX_ENTRIES, "actual": zip.len()})));
    }
    let mut total: u64 = 0;
    for i in 0..zip.len() {
        if let Ok(entry) = zip.by_index_raw(i) {
            total = total.saturating_add(entry.size());
        }
    }
    if total > MAX_UNPACKED_BYTES {
        return Err(CliError::new(
            "limit_exceeded",
            EXIT_LIMIT,
            format!(
                "{} unpacks to {total} bytes (limit {MAX_UNPACKED_BYTES})",
                path.display()
            ),
        )
        .with_detail(
            json!({"limit": "unpacked_bytes", "max": MAX_UNPACKED_BYTES, "actual": total}),
        ));
    }
    Ok(())
}

/// The success envelope.
pub fn ok_envelope(command: &str, result: Value, warnings: &[String]) -> Value {
    json!({
        "ok": true,
        "contract": CONTRACT,
        "command": command,
        "result": result,
        "warnings": warnings,
    })
}

/// The failure envelope.
pub fn err_envelope(command: &str, err: &CliError, warnings: &[String]) -> Value {
    let mut error = json!({ "code": err.code, "message": err.message });
    if let Some(d) = &err.detail {
        error["detail"] = d.clone();
    }
    json!({
        "ok": false,
        "contract": CONTRACT,
        "command": command,
        "error": error,
        "warnings": warnings,
    })
}

/// Path → JSON string.
pub fn p(path: &Path) -> Value {
    Value::String(path.display().to_string())
}
