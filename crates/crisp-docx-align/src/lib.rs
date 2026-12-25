//! Offline cross-lingual word alignment and format transfer.
//!
//! With the `crispembed` feature, `align_texts` links the words of a text to
//! the words of its translation. The work is done by
//! [`CrispEmbed::align_words`](https://github.com/CrispStrobe/CrispEmbed/blob/main/docs/word-alignment.md),
//! a native port of awesome-align and SimAlign with no Python runtime.
//! [`transfer_format_via_words`] uses such links to carry run formatting over
//! to the translation, and `translate_runs` does both steps.
//!
//! ## Without CrispEmbed
//!
//! The default build has no encoder. It offers simple extraction functions
//! for token embeddings from elsewhere, plus the subword grouping below. Given
//! source tokens with embedding matrix `S ∈ R^{m × d}` and target
//! tokens `T ∈ R^{n × d}` (rows L2-normalised), the pairwise cosine
//! similarity is `C = S · Tᵀ`. From `C`:
//!
//!   - **`argmax_src_to_tgt`**: for each source row, pick its
//!     argmax-column. Yields `m` alignment edges.
//!   - **`argmax_tgt_to_src`**: for each target column, pick its
//!     argmax-row. Yields `n` edges.
//!   - **`intersection`**: keep only edges present in BOTH directions.
//!     High precision, low recall.
//!   - **`itermax`**: iteratively pick the global maximum, mask out its
//!     row and column, repeat — gives a one-to-one alignment until the
//!     similarity drops below `min_sim`. Good middle ground. Despite the
//!     name this is not SimAlign's itermax, which `align_texts` offers.
//!
//! ## Subword grouping
//!
//! The encoder's tokenizer (WordPiece or SentencePiece) splits surface
//! words into subwords. [`group_subwords_to_words`] re-aggregates token
//! indices into word indices using the marker convention reported by the
//! tokenizer: WordPiece continuations are prefixed `##`; SentencePiece
//! word starts are prefixed with U+2581 (`▁`).

#![deny(unsafe_code)]
#![warn(missing_docs)]

mod algorithm;
mod errors;
mod estimate;
mod format_transfer;
mod subword;
mod words;

#[cfg(feature = "crispembed")]
mod embed;

pub use algorithm::{
    argmax_src_to_tgt, argmax_tgt_to_src, cosine_matrix, intersection, itermax, AlignmentEdge,
};
pub use errors::Error;
pub use estimate::{estimate_links, word_ranges};
pub use format_transfer::{transfer_format_via_words, SourceRun, TargetRun};
pub use subword::{group_subwords_to_words, TokenizerKind, WordGroup};

#[cfg(feature = "crispembed")]
pub use crispembed::{WordAlignExtraction, WordAlignMatching, WordAlignMethod, WordAlignOptions};
#[cfg(feature = "crispembed")]
pub use embed::{align_texts, TextAlignment};
#[cfg(feature = "crispembed")]
pub use format_transfer::{translate_runs, TranslatedRuns};
