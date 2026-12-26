//! `crisp-translate` — translate every paragraph of a .docx with an LLM or an
//! offline model and keep everything that is not text.
//!
//!     input.docx
//!       │
//!       ├─ crisp_docx_core::Story::texts        text of every paragraph, also in
//!       │     notes, headers and footers
//!       │
//!       ├─ crisp-docx-llm::LlmTranslator        translate each text
//!       │     (cloud or local providers, fallback chain)
//!       │
//!       ├─ crisp-docx-align                     which words belong together
//!       │     (a model with --preserve-formatting, else an estimate)
//!       │
//!       └─ crisp_docx_core::Story::translate    write it back
//!     output.docx
//!
//! Links, images, note marks, fields and so on move to the matching place in the
//! new text. Bold, italic and other formatting of single words is only carried
//! over with `--preserve-formatting`; without it, a paragraph is formatted evenly.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, ValueEnum};

use crisp_docx_align::{estimate_links, word_ranges};
use crisp_docx_core::ns::PART_DOCUMENT;
use crisp_docx_core::{is_right_to_left, Emphasis, Links, Story, Translation, WordLinks};
use crisp_docx_llm::{
    added_lines, is_untranslated, untranslated_sentences, Glossary, Language, LlmTranslator,
    ProviderConfig, ProviderKind, TranslateOptions,
};

mod gaps;
mod labels;
mod numbers;
mod omissions;
mod pieces;
mod previous;
mod progress;
mod similar;
use numbers::NumberFormat;
use previous::Previous;
use progress::Progress;

/// Exit code if the output was written but some paragraphs are not translated.
const EXIT_INCOMPLETE: u8 = 3;

/// Stop after so many failures in a row that are not about the texts.
const HOPELESS: usize = 5;

#[derive(Parser)]
#[command(
    name = "crisp-translate",
    about,
    version,
    after_help = "Exit codes: 0 done, 1 error and no output, 2 wrong arguments, \
                  3 output written but some paragraphs are not translated"
)]
struct Cli {
    /// Input .docx path.
    input: PathBuf,

    /// Output .docx path.
    #[arg(short, long)]
    output: PathBuf,

    /// Source language name (free-form; passed into the LLM prompt).
    #[arg(long, default_value = "English")]
    source_lang: String,

    /// Target language: a name, or a code such as `de` or `de-AT`.
    #[arg(long)]
    target_lang: String,

    /// Language tag for the translated text, such as `de-AT`, by which Word
    /// checks the spelling and hyphenates. By default it follows from
    /// `--target-lang`.
    #[arg(long, value_name = "TAG")]
    target_locale: Option<String>,

    /// Leave footnotes and endnotes in the source language. They are often
    /// references, which should stay as they are.
    #[arg(long)]
    skip_notes: bool,

    /// Leave comments in the source language. They are not sent to the provider then.
    #[arg(long)]
    skip_comments: bool,

    /// Terms with a fixed translation: a text file with one per line, the term,
    /// a tab or `=`, and its translation. A term alone stays as it is.
    #[arg(long, value_name = "FILE")]
    glossary: Option<PathBuf>,

    /// An earlier version of the document and its translation. Paragraphs that have
    /// not changed since then keep that translation, with all corrections made to
    /// it, words made bold, italic, underlined, highlighted or colored, and changed
    /// links, and are not sent to the provider. A paragraph with small changes is sent
    /// together with its earlier version and translation, so that the model can keep
    /// the words.
    #[arg(long, num_args = 2, value_names = ["SOURCE", "TRANSLATION"])]
    previous: Vec<PathBuf>,

    /// LLM provider. Multiple `--provider` flags chain as fallbacks
    /// (first one tried first). When omitted, all providers whose API key
    /// env var is set are chained, in the order groq, cerebras, openai,
    /// anthropic, together, openrouter, nebius, scaleway, mistral, poe,
    /// google. A local Ollama has to be named.
    #[arg(long, value_enum)]
    provider: Vec<ProviderKindArg>,

    /// Model name. Used with the first provider in the chain. Subsequent
    /// providers fall back to their default models.
    #[arg(long)]
    model: Option<String>,

    /// Address of another server that speaks the protocol of the `--provider`, for
    /// example Ollama on another machine or, with `--provider openai`, LM Studio,
    /// llama.cpp or vLLM. Used with the first provider. Its API key is sent to that
    /// server if the environment has one.
    #[arg(long, value_name = "URL", requires = "provider")]
    base_url: Option<String>,

    /// Concurrent translation workers. Defaults to 4.
    #[arg(long, default_value_t = 4)]
    concurrency: usize,

    /// Don't actually call the LLM — just print extracted paragraph
    /// texts to stdout and exit. Useful for dry-running large docs.
    /// With `--previous`, print only those that would be translated.
    #[arg(long)]
    dry_run: bool,

    /// Suppress all our own status output. Translation result still
    /// goes to disk; only the per-paragraph progress lines (and the
    /// init / chain / summary lines) on stderr are gated.
    ///
    /// Note: this doesn't silence chatter from CrispASR / CrispEmbed
    /// C++ runtimes when those features are on — they print to stderr
    /// directly. If you need a fully quiet run, pipe `2>/dev/null`
    /// at the shell level.
    #[arg(short, long)]
    quiet: bool,

    /// Preserve intra-paragraph run formatting (bold / italic / rStyle)
    /// across the translation by aligning source ↔ target words via a
    /// multilingual encoder. Requires building with `--features align`
    /// and pointing `--align-model` at a multilingual encoder GGUF.
    #[cfg(feature = "align")]
    #[arg(long)]
    preserve_formatting: bool,

    /// Path to a word aligner GGUF (awesome-align-with-co) or a general
    /// multilingual encoder GGUF (e.g.
    /// paraphrase-multilingual-MiniLM-L12-v2.gguf). Used only when
    /// `--preserve-formatting` is set.
    #[cfg(feature = "align")]
    #[arg(long)]
    align_model: Option<PathBuf>,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum ProviderKindArg {
    Openai,
    Anthropic,
    Ollama,
    Groq,
    Openrouter,
    Together,
    Cerebras,
    Mistral,
    Nebius,
    Scaleway,
    Poe,
    Google,
    /// Offline NMT via CrispASR (m2m100 / wmt21 / madlad / gemma4-e2b).
    /// `--model <path-to.gguf>` is required; `--align-model` and `--api-key`
    /// are unused. The crate must be built with `--features nmt` for this
    /// to work at runtime; otherwise the runtime returns a config error.
    Nmt,
}

impl From<ProviderKindArg> for ProviderKind {
    fn from(p: ProviderKindArg) -> Self {
        match p {
            ProviderKindArg::Openai => ProviderKind::OpenAi,
            ProviderKindArg::Anthropic => ProviderKind::Anthropic,
            ProviderKindArg::Ollama => ProviderKind::Ollama,
            ProviderKindArg::Groq => ProviderKind::Groq,
            ProviderKindArg::Openrouter => ProviderKind::OpenRouter,
            ProviderKindArg::Together => ProviderKind::Together,
            ProviderKindArg::Cerebras => ProviderKind::Cerebras,
            ProviderKindArg::Mistral => ProviderKind::Mistral,
            ProviderKindArg::Nebius => ProviderKind::Nebius,
            ProviderKindArg::Scaleway => ProviderKind::Scaleway,
            ProviderKindArg::Poe => ProviderKind::Poe,
            ProviderKindArg::Google => ProviderKind::Google,
            ProviderKindArg::Nmt => ProviderKind::Nmt,
        }
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() -> Result<ExitCode> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();

    macro_rules! info {
        ($($arg:tt)*) => {
            if !cli.quiet { eprintln!($($arg)*); }
        };
    }

    if let Some((input, output)) = other_format(&cli.input, &cli.output) {
        anyhow::bail!(
            "the input is a .{input} file and stays one, but Word does not open it with the name \
             .{output}. Please name the output {}",
            cli.output.with_extension(&input).display()
        );
    }
    let glossary = match &cli.glossary {
        Some(path) => {
            let list = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            Glossary::parse(&list)
                .map_err(anyhow::Error::msg)
                .with_context(|| format!("glossary {}", path.display()))?
        }
        None => Glossary::default(),
    };

    // ── Step 1: open the package and extract paragraphs ───────────────
    let mut pkg = crisp_docx_core::open(&cli.input)
        .with_context(|| format!("opening {}", cli.input.display()))?;
    let mut stories: Vec<Story> = Vec::new();
    let mut paragraphs: Vec<String> = Vec::new();
    // Name of each paragraph for messages: "12", "footnotes.xml 3".
    let mut names: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let previous = match cli.previous.as_slice() {
        [source, translation] => Some(Previous::open(source, translation)?),
        _ => None,
    };
    // For each paragraph the translation that it keeps.
    let mut kept: Vec<Option<String>> = Vec::new();
    // And what is emphasized in it, for each part.
    let mut emphasized: Vec<Vec<Option<Emphasis>>> = Vec::new();
    let mut linked: Vec<Vec<Option<Links>>> = Vec::new();
    let mut parts = Story::parts(&pkg).context("reading the parts of the document")?;
    let mut drawings: Vec<String> = Vec::new();
    for part in &parts {
        let of_part = Story::drawing_parts(&pkg, part)
            .with_context(|| format!("reading the charts of {part}"))?;
        drawings.extend(of_part.into_iter().filter(|p| !parts.contains(p)));
    }
    drawings.sort();
    drawings.dedup();
    parts.extend(drawings);
    for part in parts {
        let story =
            Story::open(&pkg, &part).with_context(|| format!("reading paragraphs from {part}"))?;
        if cli.skip_notes && story.is_notes() || cli.skip_comments && story.is_comments() {
            skipped.push(part);
            continue;
        }
        let texts = story.texts();
        names.extend((0..texts.len()).map(|i| match part.strip_prefix("word/") {
            _ if part == PART_DOCUMENT => format!("{i:03}"),
            Some(file) => format!("{file} {i:03}"),
            None => format!("{part} {i:03}"),
        }));
        kept.extend(match &previous {
            Some(previous) => previous.translations(&part, &texts),
            None => vec![None; texts.len()],
        });
        emphasized.push(match &previous {
            Some(previous) => previous.emphasis(&story),
            None => Vec::new(),
        });
        linked.push(match &previous {
            Some(previous) => {
                let mut links = previous.links(&story, &pkg)?;
                // Links that are all gone were rather lost than removed.
                for (to, source) in links.iter_mut().zip(story.links(&pkg)?) {
                    if !source.is_empty() && to.as_ref().is_some_and(Links::is_empty) {
                        *to = None;
                    }
                }
                links
            }
            None => Vec::new(),
        });
        paragraphs.extend(texts);
        stories.push(story);
    }
    info!(
        "extracted {} paragraph(s) from {}",
        paragraphs.len(),
        cli.input.display()
    );

    if let Some(previous) = &previous {
        let has_words = |i: &usize| !pieces::pieces(&paragraphs[*i]).is_empty();
        let with_words = (0..paragraphs.len()).filter(has_words);
        let (is_kept, others): (Vec<usize>, _) = with_words.partition(|&i| kept[i].is_some());
        let count = is_kept.len();
        info!("{count} paragraph(s) keep their previous translation");
        if count == 0 && !others.is_empty() {
            eprintln!(
                "warning: no paragraph is the same as in {}. Is it the earlier version?",
                cli.previous[0].display()
            );
        }
        if previous.unmatched > 0 {
            eprintln!(
                "warning: for {} paragraph(s) of {} no translation was found in {}",
                previous.unmatched,
                cli.previous[0].display(),
                cli.previous[1].display()
            );
        }
    }

    if cli.dry_run {
        for ((name, t), kept) in names.iter().zip(&paragraphs).zip(&kept) {
            if kept.is_none() {
                println!("[{name}] {t}");
            }
        }
        return Ok(ExitCode::SUCCESS);
    }

    if paragraphs.iter().all(|text| text.trim().is_empty()) {
        eprintln!("warning: found no text in {}", cli.input.display());
    }

    // ── Step 2: build the LLM translator ──────────────────────────────
    let mut chosen = cli.provider.clone();
    if chosen.is_empty() {
        chosen = auto_pick_providers();
    }
    if chosen.is_empty() {
        anyhow::bail!(
            "no providers — set OPENAI_API_KEY / ANTHROPIC_API_KEY / GROQ_API_KEY \
             or pass --provider ollama for a local Ollama"
        );
    }

    let mut translator = LlmTranslator::new().with_options(TranslateOptions {
        glossary: glossary.clone(),
        ..Default::default()
    });
    for (i, p) in chosen.iter().enumerate() {
        let (model, server) = match i {
            0 => (cli.model.clone(), cli.base_url.as_deref()),
            _ => (None, None),
        };
        let cfg = build_provider_config(*p, model, server)?;
        translator = translator
            .add_provider(cfg)
            .context("instantiating provider")?;
    }
    info!("translator chain: {:?}", translator.provider_names());
    if !glossary.terms().is_empty() && translator.provider_names().contains(&"nmt") {
        eprintln!(
            "warning: the offline translation model uses the glossary only for texts that are \
             a term and nothing else"
        );
    }

    // Before the translations, which take time and may cost money.
    #[cfg(feature = "align")]
    let mut aligner = if cli.preserve_formatting {
        Some(open_aligner(cli.align_model.as_deref())?)
    } else {
        None
    };

    // ── Step 3: translate ─────────────────────────────────────────────
    // Paragraphs without words, such as an image or a page break, stay as they
    // are. A model that gets an empty text answers with something of its own.
    let with_words: Vec<usize> = (0..paragraphs.len())
        .filter(|&i| !pieces::pieces(&paragraphs[i]).is_empty())
        .collect();
    // Send equal texts once. Word stores text boxes twice, for old versions.
    let mut seen = HashSet::new();
    let mut texts: Vec<&str> = with_words
        .iter()
        .filter(|&&i| kept[i].is_none())
        .flat_map(|&i| pieces::pieces(&paragraphs[i]))
        .collect();
    texts.retain(|text| seen.insert(*text));

    // Numbers alone need no model if both languages are known.
    let source_locale = Language::locale(&cli.source_lang);
    let target_locale = cli
        .target_locale
        .clone()
        .or_else(|| Language::locale(&cli.target_lang));
    let format = |tag: &Option<String>| tag.as_deref().and_then(NumberFormat::of);
    let mut converted: HashMap<&str, String> = HashMap::new();
    if let (Some(from), Some(to)) = (format(&source_locale), format(&target_locale)) {
        texts.retain(|text| match numbers::convert(text, from, to) {
            Some(number) => {
                converted.insert(text, number);
                false
            }
            None => true,
        });
    }

    let mut progress = Progress::open(
        &cli.output,
        &cli.source_lang,
        &cli.target_lang,
        glossary.clone(),
    )?;
    if progress.len() > 0 {
        info!(
            "continuing with {} translation(s) from {}",
            progress.len(),
            progress.path().display()
        );
    }
    // New labels, captions and lines of a table of contents follow those that are kept.
    for (source, translation) in paragraphs.iter().zip(&kept) {
        let Some(translation) = translation else {
            continue;
        };
        for (piece, translation) in pieces::pairs(source, translation) {
            if progress.get(piece).is_none() && glossary.unused(piece, translation).is_empty() {
                progress.add(piece, translation.to_string())?;
            }
            if progress.get(piece).is_some() && seen.insert(piece) {
                texts.push(piece);
            }
        }
    }
    // Keeping the word order helps the aligner but makes the text worse.
    #[cfg(feature = "align")]
    let keep_order = aligner.is_some();
    #[cfg(not(feature = "align"))]
    let keep_order = false;
    // Of labels such as "Figure 1.2" one goes first and the others follow it.
    // Those that cannot are translated on their own.
    follow_labels(&texts, &mut progress)?;
    // For texts that have changed a little, what they were before.
    let examples = previous.as_ref().map(Previous::examples);
    let earlier: HashMap<&str, (&str, &str)> = match &examples {
        Some(examples) => {
            let new = texts.iter().filter(|text| progress.get(text).is_none());
            new.filter_map(|&text| Some((text, examples.find(text)?)))
                .collect()
        }
        None => HashMap::new(),
    };
    let had: HashSet<&str> = texts
        .iter()
        .copied()
        .filter(|text| progress.get(text).is_some())
        .collect();
    let mut kinds = HashSet::new();
    let first: Vec<&str> = texts
        .iter()
        .copied()
        .filter(|text| progress.get(text).is_none())
        .filter(|text| labels::words(text).map_or(true, |words| kinds.insert(words)))
        .collect();
    let (mut progress, mut errors) =
        translate_all(&translator, &first, &earlier, progress, keep_order, &cli).await?;
    follow_labels(&texts, &mut progress)?;
    let is_tried = |text: &&str| progress.get(text).is_some() || errors.contains_key(text);
    if first.iter().all(is_tried) {
        let rest: Vec<&str> = texts.iter().copied().filter(|t| !is_tried(t)).collect();
        if !rest.is_empty() {
            let (all, more) =
                translate_all(&translator, &rest, &earlier, progress, keep_order, &cli).await?;
            progress = all;
            errors.extend(more);
        }
    }
    let new: HashSet<&str> = texts.iter().copied().filter(|t| !had.contains(t)).collect();
    complete(
        &translator,
        &texts,
        &new,
        &earlier,
        &mut progress,
        keep_order,
        &cli,
    )
    .await?;
    for (text, &before) in &earlier {
        let translation = progress.get(text);
        let kept = translation.and_then(|t| similar::keep_sentences(text, before, t));
        if let Some(kept) = kept {
            progress.add(text, kept)?;
        }
    }
    agree_on_labels(&texts, &mut progress)?;
    agree_on_captions(&texts, &mut progress)?;
    restore_references(&texts, &mut progress)?;
    let known = |piece: &str| match converted.get(piece) {
        Some(number) => Some(number.as_str()),
        None => progress.get(piece),
    };

    let mut translations: Vec<Option<Translation>> = vec![None; paragraphs.len()];
    let mut succeeded = 0;
    let mut untranslated = Vec::new();
    let mut partly = Vec::new();
    let mut longer = Vec::new();
    let is_other = Language::parse(&cli.source_lang).code != Language::parse(&cli.target_lang).code;
    let mut without_change = Vec::new();
    let mut without_term: Vec<(&str, Vec<String>)> = Vec::new();
    let mut other_numbers: Vec<String> = Vec::new();
    for &i in &with_words {
        let name = &names[i];
        let source = &paragraphs[i];
        let text = match (&kept[i], pieces::replace(source, known)) {
            (Some(text), _) => text.clone(),
            (None, Ok(text)) => text,
            (None, Err(piece)) => {
                if let Some(e) = errors.get(piece) {
                    let place = place(name, source);
                    eprintln!(
                        "warning: paragraph {place}: not translated, keeping the source text: {e}"
                    );
                }
                continue;
            }
        };
        succeeded += 1;
        let place = place(name, &text);
        if is_untranslated(source, &text) {
            untranslated.push(place.clone());
        } else if kept[i].is_none() && is_other && untranslated_sentences(source, &text) > 0 {
            partly.push(place.clone());
        }
        if kept[i].is_none() && added_lines(source, &text) > 0 {
            longer.push(place.clone());
        }
        let is_ignored = |piece: &&str| {
            let earlier = earlier.get(piece).map(|(_, to)| *to);
            earlier.is_some() && earlier == progress.get(piece)
        };
        if kept[i].is_none() && pieces::pieces(source).iter().any(is_ignored) {
            without_change.push(place.clone());
        }
        let (lost, new) = numbers::changed(source, &text);
        if !lost.is_empty() {
            other_numbers.push(format!("{place} lacks {}", lost.join(" and ")));
        }
        if !new.is_empty() {
            other_numbers.push(format!(
                "{place} has {}, which the source has not",
                new.join(" and ")
            ));
        }
        for term in glossary.unused(source, &text) {
            let term = term.source.as_str();
            match without_term.iter_mut().find(|(t, _)| *t == term) {
                Some((_, places)) => places.push(place.clone()),
                None => without_term.push((term, vec![place.clone()])),
            }
        }

        #[allow(unused_mut)]
        let mut links = estimate_links(source, &text);
        #[allow(unused_mut)]
        let mut run_formatting = false;
        #[cfg(feature = "align")]
        if let Some(model) = aligner.as_mut() {
            if let Some(aligned) = align_words(model, &place, source, &text) {
                links = aligned;
                run_formatting = true;
            }
        }
        translations[i] = Some(Translation {
            words: WordLinks {
                src_words: word_ranges(source),
                tgt_words: word_ranges(&text),
                links,
            },
            text,
            run_formatting,
        });
    }
    info!(
        "{succeeded}/{} paragraph(s) translated successfully",
        with_words.len()
    );
    let failed = with_words.len() - succeeded;
    let new: Vec<(&str, (&str, &str))> = (0..paragraphs.len())
        .filter(|&i| kept[i].is_none())
        .filter_map(|i| Some((i, translations[i].as_ref()?)))
        .map(|(i, to)| {
            (
                names[i].as_str(),
                (paragraphs[i].as_str(), to.text.as_str()),
            )
        })
        .collect();
    let pairs: Vec<(&str, &str)> = new.iter().map(|(_, pair)| *pair).collect();
    let short: Vec<String> = omissions::omissions(&pairs)
        .into_iter()
        .map(|i| place(new[i].0, new[i].1 .1))
        .collect();
    if !short.is_empty() {
        eprintln!(
            "warning: check {} paragraph(s) whose translation is short and has fewer sentences \
             than the source:{}",
            short.len(),
            list(&short)
        );
    }
    if !untranslated.is_empty() {
        eprintln!(
            "warning: the model returned {} paragraph(s) in the source language:{}",
            untranslated.len(),
            list(&untranslated)
        );
    }
    if !longer.is_empty() {
        eprintln!(
            "warning: {} translation(s) have more lines than the source, perhaps a comment of the \
             model:{}",
            longer.len(),
            list(&longer)
        );
    }
    if !partly.is_empty() {
        eprintln!(
            "warning: {} translation(s) contain a sentence in the source language:{}",
            partly.len(),
            list(&partly)
        );
    }
    if !without_change.is_empty() {
        eprintln!(
            "warning: check {} paragraph(s) that have changed in the source but have the same \
             translation as before:{}",
            without_change.len(),
            list(&without_change)
        );
    }
    for change in other_numbers {
        eprintln!("warning: check the numbers: the translation of paragraph {change}");
    }
    for (term, places) in without_term {
        eprintln!(
            "warning: {term:?} is not translated as in the glossary in paragraph(s){}",
            list(&places)
        );
    }

    // ── Step 4: write back ────────────────────────────────────────────
    let before = pkg.clone();
    let mut rest = translations.as_slice();
    let looks = emphasized.into_iter().zip(linked);
    for (story, (mut emphasized, linked)) in stories.iter_mut().zip(looks) {
        let (own, others) = rest.split_at(story.texts().len());
        rest = others;
        if own.iter().all(Option::is_none) {
            continue;
        }
        // A translation without any emphasis can be from a run that lost it.
        for ((to, source), new) in emphasized.iter_mut().zip(story.emphasis()).zip(own) {
            let finds_it = new.as_ref().is_some_and(|new| new.run_formatting);
            if finds_it && !source.is_even() && to.as_ref().is_some_and(Emphasis::is_even) {
                *to = None;
            }
        }
        story
            .translate(own)
            .and_then(|()| story.set_emphasis(&emphasized))
            .and_then(|()| story.set_links(&mut pkg, &linked))
            .with_context(|| format!("writing the translation into {}", story.part()))?;
        story.save(&mut pkg);
    }
    // Hints of empty content controls, which are in the text as well. Other building
    // blocks are not part of the document and are not sent to the provider.
    if let Some(part) = Story::glossary_part(&pkg).context("reading the parts of the document")? {
        let mut story = Story::open(&pkg, &part).with_context(|| format!("reading {part}"))?;
        let translations: Vec<Option<Translation>> = story
            .texts()
            .iter()
            .map(|source| {
                let is_text = !pieces::pieces(source).is_empty();
                let text = is_text.then(|| pieces::replace(source, known).ok())??;
                Some(Translation {
                    words: WordLinks {
                        src_words: word_ranges(source),
                        tgt_words: word_ranges(&text),
                        links: estimate_links(source, &text),
                    },
                    text,
                    run_formatting: false,
                })
            })
            .collect();
        story
            .translate(&translations)
            .with_context(|| format!("writing the translation into {part}"))?;
        story.save(&mut pkg);
    }
    crisp_docx_core::update_chart_data(&mut pkg, &before).context("updating the data of charts")?;
    crisp_docx_core::update_bound_text(&mut pkg, &before)
        .context("updating the data of content controls")?;
    // Only if the title is a text of the document: nothing else goes to a provider.
    crisp_docx_core::translate_title(&mut pkg, |title| pieces::replace(title, known).ok())
        .context("translating the title in the file properties")?;
    match target_locale {
        Some(to) => {
            let from = source_locale;
            crisp_docx_core::set_language(&mut pkg, from.as_deref(), &to, &skipped)
                .context("marking the text as the target language")?;
            let right_to_left = is_right_to_left(&to);
            if right_to_left || from.as_deref().is_some_and(is_right_to_left) {
                crisp_docx_core::set_direction(&mut pkg, right_to_left)
                    .context("changing the writing direction")?;
            }
        }
        None => eprintln!(
            "warning: Word will check the spelling as before the translation, because the \
             language tag of {:?} is not known. The writing direction stays, too. Set it with --target-locale, e.g. de-AT",
            cli.target_lang
        ),
    }
    crisp_docx_core::save(&pkg, &cli.output)
        .with_context(|| format!("saving to {}", cli.output.display()))?;
    info!("wrote {}", cli.output.display());

    if failed > 0 {
        eprintln!(
            "warning: {failed} of {} paragraph(s) are not translated. Run the same command again \
             to translate only these; the others are kept in {}",
            with_words.len(),
            progress.path().display()
        );
        return Ok(ExitCode::from(EXIT_INCOMPLETE));
    }
    progress.finish();
    Ok(ExitCode::SUCCESS)
}

/// The extensions of two files if they stand for different formats of Word.
fn other_format(input: &Path, output: &Path) -> Option<(String, String)> {
    let format = |path: &Path| {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        let is_word = matches!(&*extension, "docx" | "docm" | "dotx" | "dotm");
        is_word.then_some(extension)
    };
    let formats = (format(input)?, format(output)?);
    (formats.0 != formats.1).then_some(formats)
}

/// Load the alignment model and check that it can align words: some models,
/// e.g. decoders, load but cannot.
#[cfg(feature = "align")]
fn open_aligner(path: Option<&std::path::Path>) -> Result<crispembed::CrispEmbed> {
    use crisp_docx_align::{align_texts, WordAlignOptions};

    let path = path.context("--preserve-formatting requires --align-model <path-to-gguf>")?;
    let mut model =
        crispembed::CrispEmbed::new(path.to_str().context("non-UTF-8 align-model path")?, 4)
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("loading align model {}", path.display()))?;
    align_texts(&mut model, "one", "one", &WordAlignOptions::default())
        .with_context(|| format!("{} cannot align words", path.display()))?;
    Ok(model)
}

/// Word links from the aligner; `None` if it finds none.
#[cfg(feature = "align")]
fn align_words(
    model: &mut crispembed::CrispEmbed,
    paragraph: &str,
    source: &str,
    translation: &str,
) -> Option<Vec<(usize, usize)>> {
    use crisp_docx_align::{align_texts, WordAlignOptions};

    let problem = match align_texts(model, source, translation, &WordAlignOptions::default()) {
        Ok(alignment) if !alignment.word_edges.is_empty() => return Some(alignment.word_edges),
        Ok(_) => "no words match".to_string(),
        Err(e) => e.to_string(),
    };
    eprintln!("warning: paragraph {paragraph}: formatting not carried over: {problem}");
    None
}

/// The name of a paragraph with the beginning of its `text`, by which it can be found.
fn place(name: &str, text: &str) -> String {
    const LENGTH: usize = 50;
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some((end, _)) = text.char_indices().nth(LENGTH) else {
        return format!("{name} “{text}”");
    };
    let start = &text[..end];
    // Not in the middle of a word, if there are spaces.
    let start = match start.rsplit_once(' ') {
        Some((words, _)) if !text[end..].starts_with(' ') => words,
        _ => start,
    };
    format!("{name} “{start} …”")
}

/// Each place in a line of its own.
fn list(places: &[String]) -> String {
    places.iter().map(|place| format!("\n  {place}")).collect()
}

/// Add the labels among `texts` that can follow one in `progress`.
fn follow_labels(texts: &[&str], progress: &mut Progress) -> Result<()> {
    let is_label = |text: &&&str| labels::words(text).is_some();
    let labels: Vec<&str> = texts.iter().filter(is_label).copied().collect();
    let mut leaders: HashMap<&str, &str> = HashMap::new();
    for &text in &labels {
        if let (Some(words), true) = (labels::words(text), progress.get(text).is_some()) {
            leaders.entry(words).or_insert(text);
        }
    }
    for text in labels {
        let leader = labels::words(text).and_then(|words| leaders.get(words));
        if let (None, Some(leader)) = (progress.get(text), leader) {
            let translation = progress.get(leader).unwrap_or_default();
            if let Some(translation) = labels::follow(text, leader, translation) {
                progress.add(text, translation)?;
            }
        }
    }
    Ok(())
}

/// Change the labels in `progress` that differ from most others with the same words.
fn agree_on_labels(texts: &[&str], progress: &mut Progress) -> Result<()> {
    let mut groups: HashMap<&str, Vec<&str>> = HashMap::new();
    for &text in texts {
        if let (Some(words), true) = (labels::words(text), progress.get(text).is_some()) {
            groups.entry(words).or_default().push(text);
        }
    }
    for group in groups.values() {
        let translated: Vec<(&str, &str)> = group
            .iter()
            .filter_map(|&text| Some((text, progress.get(text)?)))
            .collect();
        let Some((leader, translation)) = labels::leader(&translated) else {
            continue;
        };
        let changed: Vec<(&str, String)> = translated
            .iter()
            .filter_map(|&(text, old)| {
                let new = labels::follow(text, leader, translation)?;
                (new != old).then_some((text, new))
            })
            .collect();
        for (text, new) in changed {
            progress.add(text, new)?;
        }
    }
    Ok(())
}

/// Give labels and captions in `progress` of the same kind the same words. A model
/// wrote "Tableau 1 : ..." and "Table 2 : ..." for two tables.
fn agree_on_captions(texts: &[&str], progress: &mut Progress) -> Result<()> {
    let mut changed: Vec<(&str, String)> = Vec::new();
    {
        let labels: Vec<(&str, &str, (&str, &str))> = texts
            .iter()
            .filter_map(|&text| {
                let translation = progress.get(text)?;
                let words = labels::translated_words(text, translation)?;
                Some((text, translation, words))
            })
            .collect();
        let words: Vec<(&str, &str)> = labels.iter().map(|label| label.2).collect();
        let common = labels::common_words(&words);
        for (text, translation, (kind, old)) in labels {
            if common[kind] != old {
                changed.push((text, translation.replacen(old, common[kind], 1)));
            }
        }
    }
    for (text, new) in changed {
        progress.add(text, new)?;
    }
    Ok(())
}

/// Give references to labels in `progress` the number that the label has.
fn restore_references(texts: &[&str], progress: &mut Progress) -> Result<()> {
    let mut labels = labels::References::default();
    for &text in texts {
        if let Some(translation) = progress.get(text) {
            labels.add(text, translation);
        }
    }
    for &text in texts {
        let restored = progress.get(text).and_then(|t| labels.restore(text, t));
        if let Some(new) = restored {
            progress.add(text, new)?;
        }
    }
    Ok(())
}

/// Translate `texts` and add them to `progress`. Returns the errors by text; a
/// text that was not tried has none.
async fn translate_all<'a>(
    translator: &LlmTranslator,
    texts: &[&'a str],
    earlier: &HashMap<&str, (&str, &str)>,
    mut progress: Progress,
    keep_order: bool,
    cli: &Cli,
) -> Result<(Progress, HashMap<&'a str, crisp_docx_llm::Error>)> {
    use futures::stream::{self, StreamExt};

    let total = texts.len();
    let started = std::time::Instant::now();
    let mut answers = stream::iter(texts)
        .map(|&text| async move {
            let earlier = earlier.get(text).copied();
            (text, ask(translator, text, earlier, keep_order, cli).await)
        })
        .buffer_unordered(cli.concurrency.max(1));

    let mut errors = HashMap::new();
    let mut failures_in_a_row = 0;
    let mut n = 0;
    while let Some((text, answer)) = answers.next().await {
        n += 1;
        match answer {
            Ok(translation) => {
                failures_in_a_row = 0;
                progress.add(text, translation)?;
            }
            Err(e) => {
                failures_in_a_row += usize::from(!e.is_about_text());
                errors.insert(text, e);
            }
        }
        if !cli.quiet && (n % 5 == 0 || n == total) {
            let per_second = n as f64 / started.elapsed().as_secs_f64().max(1e-3);
            let eta = ((total - n) as f64 / per_second) as u64;
            eprintln!(
                "  …{n}/{total}  {:.1} par/min  ETA {eta}s",
                per_second * 60.0
            );
        }
        if failures_in_a_row == HOPELESS && n < total {
            eprintln!("warning: {HOPELESS} failures in a row, not trying the rest");
            break;
        }
    }
    drop(answers);
    if progress.len() == 0 {
        if let Some(e) = errors.into_values().next() {
            anyhow::bail!("no paragraph could be translated, nothing written: {e}");
        }
        return Ok((progress, HashMap::new()));
    }
    Ok((progress, errors))
}

async fn ask(
    translator: &LlmTranslator,
    text: &str,
    earlier: Option<(&str, &str)>,
    keep_order: bool,
    cli: &Cli,
) -> Result<String, crisp_docx_llm::Error> {
    let (src, tgt) = (&cli.source_lang, &cli.target_lang);
    match earlier {
        Some(earlier) => {
            translator
                .translate_changed_text(text, earlier, src, tgt, keep_order)
                .await
        }
        None => {
            translator
                .translate_text_with(text, src, tgt, keep_order)
                .await
        }
    }
}

/// Ask once more for the `new` translations that probably lack a sentence, with the
/// other prompt, and take the answer if it is complete.
async fn complete(
    translator: &LlmTranslator,
    texts: &[&str],
    new: &HashSet<&str>,
    earlier: &HashMap<&str, (&str, &str)>,
    progress: &mut Progress,
    keep_order: bool,
    cli: &Cli,
) -> Result<()> {
    // The offline models would give the same answer again.
    if translator.provider_names() == ["nmt"] {
        return Ok(());
    }
    let known = texts
        .iter()
        .filter_map(|&text| Some((text, progress.get(text)?.to_string())));
    let mut known: Vec<(&str, String)> = known.collect();
    let find = |known: &[(&str, String)]| {
        let pairs: Vec<(&str, &str)> = known.iter().map(|(a, b)| (*a, b.as_str())).collect();
        omissions::omissions(&pairs)
    };
    let mut short = find(&known);
    short.retain(|&i| new.contains(known[i].0));
    if !short.is_empty() && !cli.quiet {
        eprintln!(
            "asking again for {} text(s) whose translation probably lacks a sentence",
            short.len()
        );
    }
    for i in short {
        let text = known[i].0;
        let answer = ask(
            translator,
            text,
            earlier.get(text).copied(),
            !keep_order,
            cli,
        )
        .await;
        let Ok(answer) = answer else { continue };
        let before = std::mem::replace(&mut known[i].1, answer);
        if find(&known).contains(&i) {
            known[i].1 = before;
        } else {
            progress.add(text, known[i].1.clone())?;
        }
    }
    Ok(())
}

fn auto_pick_providers() -> Vec<ProviderKindArg> {
    // Preference order: a) cheapest / fastest (Groq, Cerebras) first
    // because they're rate-limited free tiers good for batch work;
    // b) cloud frontier (OpenAI, Anthropic) next; c) Together /
    // OpenRouter / Nebius / Scaleway / Mistral / Poe last. Ollama is
    // local and intentionally not auto-picked.
    let mut out = Vec::new();
    let candidates = [
        (ProviderKindArg::Groq, "GROQ_API_KEY"),
        (ProviderKindArg::Cerebras, "CEREBRAS_API_KEY"),
        (ProviderKindArg::Openai, "OPENAI_API_KEY"),
        (ProviderKindArg::Anthropic, "ANTHROPIC_API_KEY"),
        (ProviderKindArg::Together, "TOGETHER_API_KEY"),
        (ProviderKindArg::Openrouter, "OPENROUTER_API_KEY"),
        (ProviderKindArg::Nebius, "NEBIUS_API_KEY"),
        (ProviderKindArg::Scaleway, "SCALEWAY_API_KEY"),
        (ProviderKindArg::Mistral, "MISTRAL_API_KEY"),
        (ProviderKindArg::Poe, "POE_API_KEY"),
        (ProviderKindArg::Google, "GOOGLEAI_API_KEY"),
    ];
    for (kind, var) in candidates {
        if std::env::var(var).is_ok() {
            out.push(kind);
        }
    }
    out
}

fn build_provider_config(
    kind: ProviderKindArg,
    model: Option<String>,
    server: Option<&str>,
) -> Result<ProviderConfig> {
    let base_url = server.map(|url| base_url(url, kind)).transpose()?;
    let (api_key_env, default_model): (Option<&str>, &str) = match kind {
        ProviderKindArg::Openai => (Some("OPENAI_API_KEY"), "gpt-4o-mini"),
        ProviderKindArg::Anthropic => (Some("ANTHROPIC_API_KEY"), "claude-sonnet-5-6"),
        ProviderKindArg::Groq => (Some("GROQ_API_KEY"), "llama-3.3-70b-versatile"),
        ProviderKindArg::Ollama => (None, "llama3.2"),
        ProviderKindArg::Openrouter => (
            Some("OPENROUTER_API_KEY"),
            "meta-llama/llama-3.3-70b-instruct",
        ),
        ProviderKindArg::Together => (
            Some("TOGETHER_API_KEY"),
            "meta-llama/Llama-3.3-70B-Instruct-Turbo",
        ),
        ProviderKindArg::Cerebras => (Some("CEREBRAS_API_KEY"), "llama-3.3-70b"),
        ProviderKindArg::Mistral => (Some("MISTRAL_API_KEY"), "mistral-large-latest"),
        ProviderKindArg::Nebius => (Some("NEBIUS_API_KEY"), "meta-llama/Llama-3.3-70B-Instruct"),
        ProviderKindArg::Scaleway => (Some("SCALEWAY_API_KEY"), "llama-3.3-70b-instruct"),
        ProviderKindArg::Poe => (Some("POE_API_KEY"), "GPT-4o-mini"),
        ProviderKindArg::Google => (Some("GOOGLEAI_API_KEY"), "gemini-2.0-flash"),
        // NMT loads a GGUF file from disk — no env-driven API key,
        // and the `model` arg carries the path verbatim. The caller
        // MUST pass `--model /path/to/m2m100-…gguf` for this to work.
        ProviderKindArg::Nmt => (None, ""),
    };
    let api_key = match api_key_env {
        // A server of one's own often asks for none.
        Some(var) if base_url.is_some() && !matches!(kind, ProviderKindArg::Anthropic) => {
            std::env::var(var).ok()
        }
        Some(var) => Some(std::env::var(var).map_err(|_| {
            anyhow::anyhow!(
                "{} provider: env var {} not set",
                ProviderKind::from(kind).name(),
                var
            )
        })?),
        None => None,
    };
    Ok(ProviderConfig {
        kind: kind.into(),
        api_key,
        model: model.unwrap_or_else(|| default_model.to_string()),
        base_url,
    })
}

/// The address of a server as the provider needs it: `http://host:11434` gets the usual
/// path, one with a path stays.
fn base_url(url: &str, kind: ProviderKindArg) -> Result<String> {
    let path = match kind {
        ProviderKindArg::Nmt => anyhow::bail!("--base-url: nmt runs offline and has no server"),
        ProviderKindArg::Ollama => "/api",
        _ => "/v1",
    };
    let url = url.trim().trim_end_matches('/');
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"));
    match rest {
        Some(rest) if rest.contains('/') => Ok(url.to_string()),
        Some(rest) if !rest.is_empty() => Ok(format!("{url}{path}")),
        _ => anyhow::bail!("--base-url: {url:?} does not begin with http:// or https://"),
    }
}

// Re-export the provider name helper for error messages.
trait ProviderKindName {
    fn name(&self) -> &'static str;
}

impl ProviderKindName for ProviderKind {
    fn name(&self) -> &'static str {
        match self {
            ProviderKind::OpenAi => "openai",
            ProviderKind::Anthropic => "anthropic",
            ProviderKind::Ollama => "ollama",
            ProviderKind::Groq => "groq",
            ProviderKind::OpenRouter => "openrouter",
            ProviderKind::Together => "together",
            ProviderKind::Cerebras => "cerebras",
            ProviderKind::Mistral => "mistral",
            ProviderKind::Nebius => "nebius",
            ProviderKind::Scaleway => "scaleway",
            ProviderKind::Poe => "poe",
            ProviderKind::Google => "google",
            ProviderKind::Nmt => "nmt",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crisp_docx_align::{transfer_format_via_words, SourceRun};
    use crisp_docx_core::Package;

    #[test]
    fn base_urls() {
        use ProviderKindArg::{Nmt, Ollama, Openai};
        for (given, kind, url) in [
            ("http://10.0.0.5:11434", Ollama, "http://10.0.0.5:11434/api"),
            (
                "http://10.0.0.5:11434/api/",
                Ollama,
                "http://10.0.0.5:11434/api",
            ),
            ("http://localhost:1234/", Openai, "http://localhost:1234/v1"),
            (
                "https://llm.example/a/v2",
                Openai,
                "https://llm.example/a/v2",
            ),
        ] {
            assert_eq!(base_url(given, kind).unwrap(), url);
        }
        for (given, kind) in [
            ("localhost:1234", Openai),
            ("http://", Openai),
            ("http://a", Nmt),
        ] {
            assert!(base_url(given, kind).is_err(), "{given}");
        }
        // The key of the environment, if any, is not required for another server.
        let config = build_provider_config(Openai, None, Some("http://localhost:1234")).unwrap();
        assert_eq!(config.base_url.as_deref(), Some("http://localhost:1234/v1"));
        // Without --provider, the key of whichever service is set would go there.
        let args = [
            "crisp-translate",
            "a.docx",
            "-o",
            "b.docx",
            "--target-lang",
            "de",
        ];
        let args = args.into_iter().chain(["--base-url", "http://localhost"]);
        assert!(Cli::try_parse_from(args.clone()).is_err());
        assert!(Cli::try_parse_from(args.chain(["--provider", "ollama"])).is_ok());
    }

    fn package(body: &str) -> Package {
        let mut zip = Package::new();
        zip.set_part(
            PART_DOCUMENT,
            format!("<w:document><w:body>{body}</w:body></w:document>").into_bytes(),
        );
        zip
    }

    #[test]
    fn places_can_be_found() {
        assert_eq!(place("003", "Der\tRat."), "003 “Der Rat.”");
        let long = "Der Rat tagte am Dienstag im Rathaus der Stadt und sprach lange darüber.";
        assert_eq!(
            place("notes 1", long),
            "notes 1 “Der Rat tagte am Dienstag im Rathaus der Stadt und …”"
        );
        assert!(place("0", &"水".repeat(60)).contains(&("水".repeat(50) + " …”")));
        assert_eq!(
            list(&["0 “A”".into(), "1 “B”".into()]),
            "\n  0 “A”\n  1 “B”"
        );
    }

    /// `Story` formats words by the same rules as `transfer_format_via_words`.
    #[test]
    fn run_formatting_agrees_with_the_align_crate() {
        let mut state = 1u64;
        let mut below = |n: usize| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize % n
        };
        for _ in 0..2000 {
            let runs: Vec<SourceRun<String>> = (0..1 + below(5))
                .map(|_| SourceRun {
                    text: ["one two", "th", "ree. four ", " five"][below(4)].into(),
                    format_id: ["b", "i", "u"][below(3)].into(),
                })
                .collect();
            // `Story` takes neighbours with equal formatting as one.
            if runs.windows(2).any(|r| r[0].format_id == r[1].format_id) {
                continue;
            }
            let source: String = runs.iter().map(|r| r.text.as_str()).collect();
            let target = ["eins zwei drei.", "vier", "fünf, sechs sieben acht"][below(3)];
            let (src_words, tgt_words) = (word_ranges(&source), word_ranges(target));
            let links: Vec<(usize, usize)> = (0..1 + below(5))
                .map(|_| (below(src_words.len()), below(tgt_words.len())))
                .collect();

            let xml: String = runs
                .iter()
                .map(|r| {
                    let (f, t) = (&r.format_id, &r.text);
                    format!("<w:r><w:rPr><w:{f}/></w:rPr><w:t>{t}</w:t></w:r>")
                })
                .collect();
            let mut pkg = package(&format!("<w:p>{xml}</w:p>"));
            let mut story = Story::open(&pkg, PART_DOCUMENT).unwrap();
            // White space at the ends is not the translation's business.
            let (lead, trail) = source.split_once(source.trim()).unwrap();
            let expected: String = transfer_format_via_words(&runs, target, &links, None)
                .iter()
                .map(|r| format!("<w:{}/>{}|", r.format_id, r.text))
                .collect();
            story
                .translate(&[Some(Translation {
                    text: target.into(),
                    words: WordLinks {
                        src_words,
                        tgt_words,
                        links,
                    },
                    run_formatting: true,
                })])
                .unwrap();
            story.save(&mut pkg);
            let xml = String::from_utf8(pkg.get_part(PART_DOCUMENT).unwrap().to_vec()).unwrap();
            let got: String = xml
                .split("<w:rPr>")
                .skip(1)
                .map(|r| {
                    let (format, rest) = r.split_once("</w:rPr>").unwrap();
                    let text = rest.split_once('>').unwrap().1.split_once('<').unwrap().0;
                    format!("{format}{text}|")
                })
                .collect();
            let got = got.strip_suffix('|').unwrap();
            let got = got.strip_suffix(trail).unwrap().to_string() + "|";
            assert_eq!(
                got.replacen(&format!("/>{lead}"), "/>", 1),
                expected,
                "{source:?}"
            );
        }
    }
}
