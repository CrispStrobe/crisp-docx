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

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, ValueEnum};

use crisp_docx_align::{estimate_links, word_ranges};
use crisp_docx_core::ns::PART_DOCUMENT;
use crisp_docx_core::{Story, Translation, WordLinks};
use crisp_docx_llm::{LlmTranslator, ProviderConfig, ProviderKind};

/// Exit code if the output was written but some paragraphs are not translated.
const EXIT_INCOMPLETE: u8 = 3;

/// Stop if this many paragraphs fail and none has worked.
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

    /// Target language name.
    #[arg(long)]
    target_lang: String,

    /// LLM provider. Multiple `--provider` flags chain as fallbacks
    /// (first one tried first). When omitted, the binary picks the
    /// first provider whose API key env var is set, in the order
    /// openai → anthropic → groq → ollama.
    #[arg(long, value_enum)]
    provider: Vec<ProviderKindArg>,

    /// Model name. Used with the first provider in the chain. Subsequent
    /// providers fall back to their default models.
    #[arg(long)]
    model: Option<String>,

    /// Concurrent translation workers. Defaults to 4.
    #[arg(long, default_value_t = 4)]
    concurrency: usize,

    /// Don't actually call the LLM — just print extracted paragraph
    /// texts to stdout and exit. Useful for dry-running large docs.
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

    // ── Step 1: open the package and extract paragraphs ───────────────
    let mut pkg = crisp_docx_core::open(&cli.input)
        .with_context(|| format!("opening {}", cli.input.display()))?;
    let mut stories: Vec<Story> = Vec::new();
    let mut paragraphs: Vec<String> = Vec::new();
    // Name of each paragraph for messages: "12", "footnotes.xml 3".
    let mut names: Vec<String> = Vec::new();
    for part in Story::parts(&pkg).context("reading the parts of the document")? {
        let story =
            Story::open(&pkg, &part).with_context(|| format!("reading paragraphs from {part}"))?;
        let texts = story.texts();
        names.extend((0..texts.len()).map(|i| match part.strip_prefix("word/") {
            _ if part == PART_DOCUMENT => format!("{i:03}"),
            Some(file) => format!("{file} {i:03}"),
            None => format!("{part} {i:03}"),
        }));
        paragraphs.extend(texts);
        stories.push(story);
    }
    info!(
        "extracted {} paragraph(s) from {}",
        paragraphs.len(),
        cli.input.display()
    );

    if cli.dry_run {
        for (name, t) in names.iter().zip(&paragraphs) {
            println!("[{name}] {t}");
        }
        return Ok(ExitCode::SUCCESS);
    }

    // ── Step 2: build the LLM translator ──────────────────────────────
    let mut chosen = cli.provider.clone();
    if chosen.is_empty() {
        chosen = auto_pick_providers();
    }
    if chosen.is_empty() {
        anyhow::bail!(
            "no providers — set OPENAI_API_KEY / ANTHROPIC_API_KEY / GROQ_API_KEY \
             or run a local Ollama, or pass --provider ..."
        );
    }

    let mut translator = LlmTranslator::new();
    for (i, p) in chosen.iter().enumerate() {
        let cfg = build_provider_config(*p, if i == 0 { cli.model.clone() } else { None })?;
        translator = translator
            .add_provider(cfg)
            .context("instantiating provider")?;
    }
    info!("translator chain: {:?}", translator.provider_names());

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
        .filter(|&i| paragraphs[i].contains(char::is_alphanumeric))
        .collect();
    // Send equal texts once. Word stores text boxes twice, for old versions.
    let mut texts: Vec<String> = Vec::new();
    let mut text_index: HashMap<&str, usize> = HashMap::new();
    for &i in &with_words {
        let text = paragraphs[i].trim();
        text_index.entry(text).or_insert_with(|| {
            texts.push(text.to_string());
            texts.len() - 1
        });
    }
    let answers = translate_with_concurrency(
        &translator,
        &texts,
        &cli.source_lang,
        &cli.target_lang,
        cli.concurrency,
        cli.quiet,
    )
    .await?;

    let mut translations: Vec<Option<Translation>> = vec![None; paragraphs.len()];
    let mut succeeded = 0;
    for &i in &with_words {
        let name = &names[i];
        let text = match &answers[text_index[paragraphs[i].trim()]] {
            Ok(text) => text.clone(),
            Err(e) => {
                eprintln!(
                    "warning: paragraph {name}: not translated, keeping the source text: {e}"
                );
                continue;
            }
        };
        succeeded += 1;
        let source = &paragraphs[i];

        #[allow(unused_mut)]
        let mut links = estimate_links(source, &text);
        #[allow(unused_mut)]
        let mut run_formatting = false;
        #[cfg(feature = "align")]
        if let Some(model) = aligner.as_mut() {
            if let Some(aligned) = align_words(model, name, source, &text) {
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

    // ── Step 4: write back ────────────────────────────────────────────
    let mut rest = translations.as_slice();
    for story in &mut stories {
        let (own, others) = rest.split_at(story.texts().len());
        rest = others;
        if own.iter().all(Option::is_none) {
            continue;
        }
        story
            .translate(own)
            .with_context(|| format!("writing the translation into {}", story.part()))?;
        story.save(&mut pkg);
    }
    crisp_docx_core::save(&pkg, &cli.output)
        .with_context(|| format!("saving to {}", cli.output.display()))?;
    info!("wrote {}", cli.output.display());

    if failed > 0 {
        eprintln!(
            "warning: {failed} of {} paragraph(s) are not translated",
            with_words.len()
        );
        return Ok(ExitCode::from(EXIT_INCOMPLETE));
    }
    Ok(ExitCode::SUCCESS)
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

async fn translate_with_concurrency(
    translator: &LlmTranslator,
    texts: &[String],
    src: &str,
    tgt: &str,
    concurrency: usize,
    quiet: bool,
) -> Result<Vec<Result<String, crisp_docx_llm::Error>>> {
    use futures::stream::{self, StreamExt};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    // `buffered(N)` preserves input order — head-of-line blocking is
    // fine here because all paragraphs take similar time. Using
    // `buffer_unordered` here is a **bug**: the output vec ends up in
    // completion order rather than paragraph order, and the caller
    // zips it against the original paragraphs by index, scrambling
    // the document.
    let done = AtomicUsize::new(0);
    let total = texts.len();
    let started = Instant::now();
    let mut answers = stream::iter(texts.iter())
        .map(|t| {
            let done = &done;
            async move {
                let r = translator.translate_text(t, src, tgt).await;
                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                if !quiet && (n % 5 == 0 || n == total) {
                    let elapsed = started.elapsed().as_secs_f64().max(1e-3);
                    let rate_per_s = n as f64 / elapsed;
                    let rate_per_min = rate_per_s * 60.0;
                    let remaining = total.saturating_sub(n);
                    let eta = if rate_per_s > 1e-3 {
                        (remaining as f64 / rate_per_s) as u64
                    } else {
                        0
                    };
                    eprintln!("  …{n}/{total}  {rate_per_min:.1} par/min  ETA {eta}s",);
                }
                r
            }
        })
        .buffered(concurrency.max(1));

    let mut outs = Vec::with_capacity(total);
    while let Some(answer) = answers.next().await {
        outs.push(answer);
        let enough = outs.len() == total.min(HOPELESS);
        if enough && outs.iter().all(std::result::Result::is_err) {
            if let Some(Err(e)) = outs.pop() {
                anyhow::bail!("no paragraph could be translated, nothing written: {e}");
            }
        }
    }
    Ok(outs)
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

fn build_provider_config(kind: ProviderKindArg, model: Option<String>) -> Result<ProviderConfig> {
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
        base_url: None,
    })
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

    fn package(body: &str) -> Package {
        let mut zip = Package::new();
        zip.set_part(
            PART_DOCUMENT,
            format!("<w:document><w:body>{body}</w:body></w:document>").into_bytes(),
        );
        zip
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
