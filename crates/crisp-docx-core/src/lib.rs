//! `crisp-docx-core` — pure Rust primitives for surgical edits on `.docx`
//! (OOXML) packages.
//!
//! See [`PLAN.md`](https://github.com/CrispStrobe/crisp-docx/blob/main/PLAN.md)
//! for scope and the operations roadmap. The public API surface evolves
//! across phases; everything `pub use`'d from this module is considered
//! stable for the current minor version.
//!
//! # Example
//!
//! ```no_run
//! use crisp_docx_core::{open, save, strip_rsids};
//!
//! let mut pkg = open("paper.docx")?;
//! let removed = strip_rsids(&mut pkg)?;
//! eprintln!("stripped {removed} rsid/paraId attributes");
//! save(&pkg, "paper.clean.docx")?;
//! # Ok::<(), crisp_docx_core::Error>(())
//! ```

#![deny(unsafe_code)]
#![warn(missing_docs)]

pub mod error;
pub mod ns;
pub mod package;
pub mod xml_tree;

mod blueprint;
mod bound_text;
mod chart_data;
mod check;
mod clean_runs;
mod description;
mod direction;
mod drawing;
mod emphasis;
mod footnote_format;
mod heading_inference;
mod inline_md;
mod language;
mod links;
mod normalize_tags;
mod note_injection;
mod note_styles;
mod notes_check;
mod notes_kind;
mod notes_merge;
mod paragraph_runs;
mod paragraph_text;
mod quote_style;
mod rsid_strip;
mod sanitize;
mod steps;
mod story;
mod strip_paragraph_bold;
mod style_classify;
mod style_mapper;
mod transplant;
mod typography;
mod usual_form;
mod versions;

pub use blueprint::{analyze_blueprint, BlueprintSchema, SectionInfo};
pub use bound_text::{translate_title, update_bound_text};
pub use chart_data::update_chart_data;
pub use check::{check_package, CheckFinding, CheckReport};
pub use clean_runs::clean_runs;
pub use direction::{is_right_to_left, set_direction};
pub use emphasis::Emphasis;
pub use error::{Error, Result};
pub use footnote_format::{apply_footnote_format, extract_footnote_format, FootnoteFormat};
pub use heading_inference::{
    apply_heading_inferences, apply_headings_in_place, infer_heading_levels, HeadingInference,
    InPlaceHeadingReport,
};
pub use language::set_language;
pub use links::Links;
pub use normalize_tags::normalize_tags;
pub use note_injection::{inject_footnotes, InjectionReport};
pub use notes_check::{check_notes, InlineMarker, NoteId, NotesCheckReport, MAX_LISTED_MARKERS};
pub use notes_kind::{convert_notes_kind, NotesKind};
pub use notes_merge::{has_both_note_kinds, merge_notes_kind};
pub use package::Package;
pub use paragraph_runs::{
    extract_paragraphs as extract_paragraph_runs, replace_paragraphs as replace_paragraph_runs,
    ParagraphInfo, Run,
};
pub use paragraph_text::{extract_paragraph_texts, replace_paragraph_texts};
pub use quote_style::{
    normalize_quotes, normalize_quotes_in_package, QuoteOptions, QuoteReport, QuoteStyle,
};
pub use rsid_strip::strip_rsids;
pub use sanitize::{sanitize, RevisionMode, SanitizeOptions, SanitizeReport};
pub use steps::{
    apply_steps, paragraph_texts, ParagraphFormat, RunFormat, SectionFormat, Step, StepReport,
    Target,
};
pub use story::{Story, Translation, WordLinks};
pub use strip_paragraph_bold::strip_paragraph_bold;
pub use style_classify::{classify_style, SemanticClass, StyleClassification};
pub use style_mapper::{apply_style_mapping, StyleIndex, StyleInfo, StyleMapper};
pub use transplant::transplant_body;
pub use typography::{typeset_text, typography_in_package, TypographyOptions, TypographyReport};
pub use versions::matching_parts;

use std::path::Path;

/// Open a `.docx` package from disk into an in-memory [`Package`].
pub fn open(path: impl AsRef<Path>) -> Result<Package> {
    Package::open(path)
}

/// Save an in-memory [`Package`] back to disk as a `.docx` zip.
pub fn save(pkg: &Package, path: impl AsRef<Path>) -> Result<()> {
    pkg.save(path)
}
