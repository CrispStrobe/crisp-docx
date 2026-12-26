//! Provider-fallback orchestrator.
//!
//! [`LlmTranslator`] holds an ordered list of providers and tries each in
//! turn. The first successful response wins. On a fatal error from one
//! provider, the next is tried. Rate limits and overload are retried by the
//! provider first; cut-off, refused and empty answers count as errors, as do
//! those that are no translation. If they all fail, the last error is bubbled up via [`Error::AllProvidersFailed`].

use std::collections::HashMap;
use std::ops::Range;

use crate::comments::{added_lines, without_comments};
use crate::providers::{Language, PromptStyle, Provider, ProviderConfig, TranslateOptions};
use crate::sentences::sentences;
use crate::Error;

/// Translation runner. Construct with [`LlmTranslator::new`] then add
/// providers via [`add_provider`](Self::add_provider). Cheap to clone if
/// you wrap in `Arc`.
pub struct LlmTranslator {
    providers: Vec<Box<dyn Provider>>,
    options: TranslateOptions,
}

impl LlmTranslator {
    /// Empty translator. Add providers before calling `translate_*`.
    pub fn new() -> Self {
        Self {
            providers: Vec::new(),
            options: TranslateOptions::default(),
        }
    }

    /// Append a provider to the fallback chain. Earlier entries are
    /// tried first.
    pub fn add_provider(mut self, cfg: ProviderConfig) -> Result<Self, Error> {
        let p = cfg.into_provider()?;
        self.providers.push(p);
        Ok(self)
    }

    /// Set sampling temperature / max tokens. Defaults to
    /// `temperature=0.3`, `max_tokens=4000` (parity with the Python
    /// LLMTranslator).
    pub fn with_options(mut self, options: TranslateOptions) -> Self {
        self.options = options;
        self
    }

    /// How many providers are configured.
    pub fn provider_count(&self) -> usize {
        self.providers.len()
    }

    /// Names of configured providers, in order.
    pub fn provider_names(&self) -> Vec<&'static str> {
        self.providers.iter().map(|p| p.name()).collect()
    }

    /// Translate a single string. Tries each provider in order;
    /// short-circuits on first success.
    ///
    /// `use_alignment_hint` reproduces the Python translator's
    /// "preserve word order for alignment" prompt variant. When `false`,
    /// a natural-fluency prompt is used.
    pub async fn translate_text(
        &self,
        text: &str,
        src_lang: &str,
        tgt_lang: &str,
    ) -> Result<String, Error> {
        self.translate_text_with(text, src_lang, tgt_lang, true)
            .await
    }

    /// Lower-level variant that lets the caller pick the prompt style.
    pub async fn translate_text_with(
        &self,
        text: &str,
        src_lang: &str,
        tgt_lang: &str,
        use_alignment_hint: bool,
    ) -> Result<String, Error> {
        let options = self.options.clone();
        self.translate(text, src_lang, tgt_lang, use_alignment_hint, options)
            .await
    }

    async fn translate(
        &self,
        text: &str,
        src_lang: &str,
        tgt_lang: &str,
        use_alignment_hint: bool,
        mut opts: TranslateOptions,
    ) -> Result<String, Error> {
        if self.providers.is_empty() {
            return Err(Error::NoProviders);
        }
        if let Some(translation) = self.options.glossary.translate(text) {
            return Ok(translation);
        }
        opts.prompt_style = if use_alignment_hint {
            PromptStyle::PreserveOrder
        } else {
            PromptStyle::Fluent
        };
        // Free-form strings (`"English"` / `"de"`) → typed Language
        // (carries both `.name` and `.code`) so each Provider impl
        // picks the right representation.
        let src = Language::parse(src_lang);
        let tgt = Language::parse(tgt_lang);
        let mut last_err: Option<Error> = None;
        for (i, p) in self.providers.iter().enumerate() {
            let is_last = i + 1 == self.providers.len();
            opts.retries = self.options.retries.min(if is_last { u32::MAX } else { 2 });
            let mut result = check(
                p.name(),
                text,
                &tgt,
                p.translate(text, &src, &tgt, &opts).await,
            );
            let unused = |out: &str| {
                if p.reads_instructions() {
                    opts.glossary.unused(text, out).len()
                } else {
                    0
                }
            };
            let untranslated = |out: &str| src.code != tgt.code && is_untranslated(text, out);
            let some_untranslated = |out: &str| {
                if src.code != tgt.code && p.reads_instructions() {
                    untranslated_sentences(text, out)
                } else {
                    0
                }
            };
            let added = |out: &str| {
                if p.reads_instructions() {
                    added_lines(text, out)
                } else {
                    0
                }
            };
            let again = match &result {
                Ok(out) => {
                    untranslated(out)
                        || some_untranslated(out) > 0
                        || added(out) > 0
                        || unused(out) > 0
                }
                Err(e) => matches!(e, Error::NotATranslation { .. }),
            };
            if again {
                // With the other prompt, since the same one can have the same effect.
                let mut other = opts.clone();
                other.prompt_style = match opts.prompt_style {
                    PromptStyle::PreserveOrder => PromptStyle::Fluent,
                    PromptStyle::Fluent => PromptStyle::PreserveOrder,
                };
                let second = p.translate(text, &src, &tgt, &other).await;
                let second = check(p.name(), text, &tgt, second);
                let is_better = match (&result, &second) {
                    (Ok(first), Ok(second)) => {
                        let faults = |out: &str| {
                            (
                                untranslated(out),
                                some_untranslated(out),
                                added(out),
                                unused(out),
                            )
                        };
                        faults(second) < faults(first)
                    }
                    (Err(_), _) => true,
                    (Ok(_), Err(_)) => false,
                };
                if is_better {
                    result = second;
                }
            }
            match result {
                Ok(out) => return Ok(out),
                Err(e) => {
                    tracing::debug!(provider = p.name(), error = %e, "translate failed");
                    last_err = Some(e);
                }
            }
        }
        Err(Error::AllProvidersFailed {
            last: Box::new(last_err.unwrap_or(Error::NoProviders)),
        })
    }

    /// Translate a text that is a changed version of an earlier one, and keep the
    /// words of its translation where the text is the same. See
    /// [`TranslateOptions::earlier`].
    pub async fn translate_changed_text(
        &self,
        text: &str,
        earlier: (&str, &str),
        src_lang: &str,
        tgt_lang: &str,
        use_alignment_hint: bool,
    ) -> Result<String, Error> {
        let mut options = self.options.clone();
        options.earlier = Some((earlier.0.to_string(), earlier.1.to_string()));
        self.translate(text, src_lang, tgt_lang, use_alignment_hint, options)
            .await
    }

    /// Translate many strings concurrently. Falls back per-string, not
    /// per-batch — i.e. one string might land on OpenAI while another
    /// falls through to Ollama. The order of the returned vec matches
    /// the input.
    ///
    /// Uses `join_all`, which is unbounded (every paragraph starts at
    /// once). For most workloads that's fine because LLM provider
    /// concurrency limits gate it server-side. For bounded fan-out
    /// see [`Self::translate_batch_bounded`].
    pub async fn translate_batch(
        &self,
        texts: &[String],
        src_lang: &str,
        tgt_lang: &str,
    ) -> Vec<Result<String, Error>> {
        let futures = texts
            .iter()
            .map(|t| async move { self.translate_text(t, src_lang, tgt_lang).await });
        futures::future::join_all(futures).await
    }

    /// Translate many strings with at most `concurrency` in-flight at
    /// a time. **Preserves input order in the returned Vec** — the
    /// usual gotcha is `futures::buffer_unordered` which yields in
    /// completion order; this method uses `buffered()` so callers
    /// can safely zip the output against the input slice by index.
    ///
    /// Failure handling: each input gets its own `Result`. A failure
    /// on one paragraph doesn't abort the rest.
    pub async fn translate_batch_bounded(
        &self,
        texts: &[String],
        src_lang: &str,
        tgt_lang: &str,
        concurrency: usize,
    ) -> Vec<Result<String, Error>> {
        use futures::stream::{self, StreamExt};
        let conc = concurrency.max(1);
        stream::iter(texts.iter())
            .map(|t| async move { self.translate_text(t, src_lang, tgt_lang).await })
            .buffered(conc)
            .collect()
            .await
    }

    /// Borrow the configured providers (for diagnostics, e.g. listing
    /// models from each).
    pub fn providers(&self) -> &[Box<dyn Provider>] {
        &self.providers
    }
}

/// Whether a model returned running text, or nearly all of it, instead of
/// translating it. References, addresses and names often stay the same rightly:
/// in them, fewer than half of the words begin with a small letter.
pub fn is_untranslated(text: &str, translation: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    let running = words.iter().filter(|w| {
        let first = w.chars().find(|c| c.is_alphanumeric());
        first.is_some_and(|c| c.is_alphabetic() && !c.is_uppercase()) && !w.contains("://")
    });
    // A Chinese or Japanese character says as much as two or three letters.
    let width = |c: char| if c >= '\u{2e80}' { 5 } else { 2 };
    let is_short = text.trim().chars().map(width).sum::<usize>() < 80;
    if is_short || 2 * running.count() < words.len() {
        return false;
    }
    let mut left: HashMap<&str, usize> = HashMap::new();
    for w in &words {
        *left.entry(w).or_default() += 1;
    }
    let (mut total, mut same) = (0, 0);
    for w in translation.split_whitespace() {
        total += 1;
        if let Some(n) = left.get_mut(w).filter(|n| **n > 0) {
            *n -= 1;
            same += 1;
        }
    }
    10 * same >= 9 * words.len().max(total)
}

/// The number of sentences of running text that a model left as they were. They can be
/// right, as a quotation in a third language is.
pub fn untranslated_sentences(text: &str, translation: &str) -> usize {
    let translated = sentences(translation);
    let stays = |from: &Range<usize>| {
        let from = &text[from.clone()];
        let mut to = translated.iter().map(|to| &translation[to.clone()]);
        to.any(|to| is_untranslated(from, to))
    };
    sentences(text).iter().filter(|s| stays(s)).count()
}

/// Removes what a reasoning model writes before its answer. Services keep that apart,
/// but local servers often do not. Some leave out the mark at the beginning.
fn without_thoughts(provider: &'static str, text: &str, out: String) -> Result<String, Error> {
    for (start, end) in [
        ("<think>", "</think>"),
        ("<thinking>", "</thinking>"),
        ("[THINK]", "[/THINK]"),
    ] {
        if text.contains(start) || text.contains(end) {
            continue;
        }
        if let Some((_, answer)) = out.rsplit_once(end) {
            return Ok(answer.trim().to_string());
        }
        if out.trim_start().starts_with(start) {
            return Err(Error::Truncated(provider));
        }
    }
    Ok(out)
}

/// Turns an answer that cannot be a translation of `text` into an error.
fn check(
    provider: &'static str,
    text: &str,
    target: &Language,
    result: Result<String, Error>,
) -> Result<String, Error> {
    let mut out = without_thoughts(provider, text, result?)?;
    let bare = without_comments(text, &out, &target.name);
    if bare.len() < out.trim().len() {
        out = bare;
    }
    if text.trim().is_empty() {
        return Ok(out);
    }
    if out.trim().is_empty() {
        return Err(Error::Empty(provider));
    }
    // Bytes of the source, since one Chinese character can be a whole word.
    if out.chars().count() > 40 + 3 * text.len() {
        let answer = out.split_whitespace().collect::<Vec<_>>().join(" ");
        return Err(Error::NotATranslation {
            provider,
            answer: answer.chars().take(80).collect(),
        });
    }
    Ok(out)
}

impl Default for LlmTranslator {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::build_translation_prompt;

    #[test]
    fn prompt_uses_alignment_clause_when_requested() {
        let en = Language::parse("English");
        let de = Language::parse("German");
        let mut opts = TranslateOptions::default();
        let p = build_translation_prompt("Hello.", &en, &de, &opts);
        assert!(p.ends_with("comments.\n\n<text>Hello.</text>"));
        opts.glossary = crate::Glossary::parse("dog=Hund\ncat=Katze\nbird=Vogel").unwrap();
        let with_terms = build_translation_prompt("The cat and the dog.", &en, &de, &opts);
        assert!(with_terms
            .ends_with("as usual:\ndog = Hund\ncat = Katze\n\n<text>The cat and the dog.</text>"));
        assert!(p.contains("Hello."));
        assert!(p.contains("from English to German"));
        assert!(p.contains("Preserve the word order"));
        assert!(!p.contains("natural, fluent"));
        opts.earlier = Some(("The dog.".into(), "Der Köter.".into()));
        let changed = build_translation_prompt("The old dog.", &en, &de, &opts);
        assert!(changed.ends_with(
            "dog = Hund\n\nAn earlier version of the text, <old>, has a translation that was \
             checked by a person, <checked>. Repeat <checked> word for word wherever the text is \
             the same as in <old>, and change only what is different.\n\n<old>The dog.</old>\n\
             <checked>Der Köter.</checked>\n\n<text>The old dog.</text>"
        ));
    }

    #[test]
    fn thoughts_are_no_translation() {
        let answer = |text: &str, out: &str| {
            check("ollama", text, &Language::parse("German"), Ok(out.into()))
        };
        for out in [
            "<think>\nA dog, so \"Hund\".\n</think>\n\nDer Hund.",
            "A dog, so \"Hund\".\n</think>\nDer Hund.",
            "[THINK]A dog.[/THINK]Der Hund.",
            "<think></think><text>Der Hund.</text>",
            "Der Hund.",
        ] {
            assert_eq!(answer("The dog.", out).unwrap(), "Der Hund.", "{out}");
        }
        let unfinished = answer("The dog.", "<think>A dog, so");
        assert!(matches!(unfinished, Err(Error::Truncated("ollama"))));
        let nothing = answer("The dog.", "<think>A dog.</think>\n");
        assert!(matches!(nothing, Err(Error::Empty("ollama"))));
        // A text about these marks keeps them.
        let about = "The model writes <think> and </think>.";
        assert_eq!(answer(about, about).unwrap(), about);
    }

    #[test]
    fn prompt_uses_fluency_clause_otherwise() {
        let en = Language::parse("English");
        let de = Language::parse("German");
        let opts = TranslateOptions {
            prompt_style: PromptStyle::Fluent,
            ..Default::default()
        };
        let p = build_translation_prompt("Hello.", &en, &de, &opts);
        assert!(p.contains("natural, fluent"));
        assert!(!p.contains("Preserve the word order"));
    }

    #[test]
    fn answers_that_are_no_translation() {
        let of = |text: &str, out: &str| {
            check("x", text, &Language::parse("German"), Ok(out.to_string()))
        };
        assert!(of("Source", "المصدر").is_ok());
        assert!(of("GmbH", "Gesellschaft mit beschränkter Haftung").is_ok());
        assert!(of("中华人民共和国", "The People's Republic of China").is_ok());
        assert!(matches!(of("Source", " \n"), Err(Error::Empty(_))));
        assert!(matches!(
            of("Source", "<text></text>"),
            Err(Error::Empty(_))
        ));
        assert_eq!(of("Source", " <text>Quelle</text>\n").unwrap(), "Quelle");
        let asked =
            "Please provide the text you would like me to translate from English to Arabic.";
        let err = of("Source", asked).unwrap_err();
        assert!(err.is_about_text());
        assert!(err.to_string().contains("Please provide the text"));
        // As part of a text that has this length anyway it is fine.
        assert!(of("Please provide the text that we have to translate.", asked).is_ok());
    }

    #[test]
    fn running_text_that_was_not_translated() {
        let text = "Resources refer to the material conditions  of a person: her income.";
        assert!(is_untranslated(text, &text.replace("  ", " ")));
        assert!(is_untranslated(
            "该方法比较所有句子，然后按顺序找到最佳匹配，因此它也适用于较弱的模型和没有对应句子的文本。",
            "该方法比较所有句子，然后按顺序找到最佳匹配，因此它也适用于较弱的模型和没有对应句子的文本。"
        ));
        let german = "Ressourcen sind die materiellen Bedingungen einer Person: ihr Einkommen.";
        assert!(!is_untranslated(text, german));

        let two = "The council met on Tuesday evening to talk about it. Nobody was absent.";
        let half = "The council met on Tuesday evening to talk about it. Niemand fehlte.";
        assert!(!is_untranslated(two, half));
        assert_eq!(untranslated_sentences(two, half), 1);
        assert_eq!(untranslated_sentences(two, german), 0);
        let chinese = "他们昨天晚上在城里的图书馆讨论了这个问题。没有人缺席。";
        let half = "他们昨天晚上在城里的图书馆讨论了这个问题。 Nobody was absent.";
        assert_eq!(untranslated_sentences(chinese, half), 1);
        // A name in Chinese stays as it is.
        assert_eq!(
            untranslated_sentences("北京大学。他来了。", "北京大学。 He came."),
            0
        );
        for same in [
            "http://www.example.org/about-us/the-different-partners",
            "Amaral, L. (2010) “Economia Portuguesa, as últimas décadas” Lisboa, Fundação dos Santos.",
            "University of Example, Faculty of Economics, Lisbon",
        ] {
            assert!(!is_untranslated(same, same), "{same}");
        }
    }

    #[test]
    fn language_parses_iso_code() {
        let l = Language::parse("de");
        assert_eq!(l.code, "de");
        assert_eq!(l.name, "German");
    }

    #[test]
    fn language_parses_human_name() {
        let l = Language::parse("German");
        assert_eq!(l.name, "German");
        assert_eq!(l.code, "de");
    }

    #[test]
    fn language_passes_unknown_through() {
        let l = Language::parse("Klingon");
        assert_eq!(l.name, "Klingon");
        assert_eq!(l.code, "Klingon");
    }

    #[test]
    fn language_handles_native_names() {
        assert_eq!(Language::parse("Deutsch").code, "de");
        assert_eq!(Language::parse("français").code, "fr");
        assert_eq!(Language::parse("中文").code, "zh");
    }

    #[tokio::test]
    async fn empty_translator_errors_no_providers() {
        let t = LlmTranslator::new();
        let err = t
            .translate_text("Hello.", "English", "German")
            .await
            .unwrap_err();
        assert!(matches!(err, Error::NoProviders));
    }
}
