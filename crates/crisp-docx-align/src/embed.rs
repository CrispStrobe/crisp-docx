//! End-to-end text alignment with a CrispEmbed model.
//!
//! This module is only compiled when the `crispembed` feature is enabled.
//! [`CrispEmbed::align_words`] runs the encoder and extracts the links with
//! awesome-align or SimAlign; this module splits the texts into words.

use crispembed::{CrispEmbed, WordAlignOptions};

use crate::errors::Error;
use crate::words::split_words;

/// Subwords per window in which CrispEmbed looks for sentence ends that belong
/// together. The aligners were made for single sentences; on whole paragraphs of
/// 150 words and more they link many words wrongly.
const PARAGRAPH_WINDOW: u32 = 128;

/// The result of aligning two strings.
#[derive(Debug)]
pub struct TextAlignment {
    /// Source words. Punctuation marks are words of their own.
    pub src_words: Vec<String>,
    /// Target words.
    pub tgt_words: Vec<String>,
    /// Links as `(src_word_idx, tgt_word_idx)`, in that order.
    pub word_edges: Vec<(usize, usize)>,
}

/// Align `src_text` and `tgt_text`, using `model` as the encoder.
///
/// `model` must be a multilingual WordPiece or SentencePiece encoder: a word
/// aligner converted for CrispEmbed (`awesome-align-with-co`), or a general one
/// such as mBERT, XLM-R or `paraphrase-multilingual-MiniLM-L12-v2`. The default
/// options pick awesome-align for the first and SimAlign for the others.
///
/// The texts may be paragraphs of any length: unless `options` has a `window`,
/// texts of several sentences are divided at sentence ends that belong together,
/// and each part is aligned alone.
pub fn align_texts(
    model: &mut CrispEmbed,
    src_text: &str,
    tgt_text: &str,
    options: &WordAlignOptions,
) -> Result<TextAlignment, Error> {
    let words = |text| -> Vec<String> {
        split_words(text)
            .iter()
            .map(|w| w.text.to_string())
            .collect()
    };
    let src_words = words(src_text);
    if src_words.is_empty() {
        return Err(Error::NoWords("source text"));
    }
    let tgt_words = words(tgt_text);
    if tgt_words.is_empty() {
        return Err(Error::NoWords("target text"));
    }
    let options = WordAlignOptions {
        window: options.window.or(Some(PARAGRAPH_WINDOW)),
        ..*options
    };
    let word_edges = model
        .align_words(&src_words, &tgt_words, &options)
        .map_err(Error::Align)?
        .iter()
        .map(|link| (link.src, link.tgt))
        .collect();
    Ok(TextAlignment {
        src_words,
        tgt_words,
        word_edges,
    })
}
