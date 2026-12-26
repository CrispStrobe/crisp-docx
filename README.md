# crisp-docx

Cross-platform OOXML (`.docx`) surgery + a complete LLM/NMT document
translation pipeline — all Rust, all offline-capable.

```text
┌─ Word document ──────────────────────────────────────────────────┐
│                                                                  │
│  paragraphs (text + run-level rPr + footnote refs + bookmarks)   │
│                                                                  │
│      ┌──────────────────┐    ┌──────────────────┐                │
│      │ crisp-docx-core  │ ─→ │ crisp-docx-llm   │ ─→ translated  │
│      │  • clean         │    │  • OpenAI / etc. │   paragraphs   │
│      │  • notes-kind    │    │  • Anthropic     │                │
│      │  • sanitize      │    │  • Ollama        │                │
│      │  • typography    │    │  • CrispASR NMT  │                │
│      │  • transplant    │    └──────────────────┘                │
│      └──────────────────┘                                        │
│                                ┌──────────────────┐              │
│                                │ crisp-docx-align │ → re-map     │
│                                │  • awesome-align,│   bold/italic│
│                                │    SimAlign      │   spans      │
│                                └──────────────────┘              │
│                                                                  │
└─ Translated Word document ───────────────────────────────────────┘
```

Sister project to:
- [`CrispStrobe/CrispTranslator`](https://github.com/CrispStrobe/CrispTranslator) — Python ancestor; this Rust port has feature parity with most of its OOXML primitives. See [`PARITY.md`](./PARITY.md).
- [`CrispStrobe/CrispSorter`](https://github.com/CrispStrobe/CrispSorter) — Tauri 2 desktop app; consumes the workspace crates directly and exposes a "Translate" UI tab.
- [`CrispStrobe/CrispEmbed`](https://github.com/CrispStrobe/CrispEmbed) — ggml-based multilingual encoder; provides word alignment for `crisp-docx-align`.
- [`CrispStrobe/CrispASR`](https://github.com/CrispStrobe/CrispASR) — ggml-based ASR + NMT engine; provides the offline m2m100 / wmt21 / madlad / gemma4-e2b backends for `crisp-docx-llm`.

## Workspace layout

| Crate | Purpose | Default features compile time |
|---|---|---|
| `crates/crisp-docx-core` | Pure-Rust OOXML primitives. Zero deps beyond `zip` + `quick-xml`. | seconds |
| `crates/crisp-docx-cli` | `crisp-docx` binary — clap-driven CLI over `core`. | seconds |
| `crates/crisp-docx-py` | PyO3 bindings → `pip install`-able wheel. | seconds |
| `crates/crisp-docx-llm` | Async LLM HTTP clients (12 providers) + optional offline NMT (CrispASR). | seconds (default) / minutes (with `nmt`) |
| `crates/crisp-docx-align` | Word aligner (awesome-align and SimAlign through CrispEmbed) and format transfer. | seconds (default) / minutes (with `crispembed`) |
| `crates/crisp-translate-cli` | `crisp-translate` binary — full docx-to-docx translation pipeline. | seconds (default) / minutes (with `align`) |

## OOXML operations covered

| Operation | Module | Use |
|---|---|---|
| Strip rsid / paraId tracking attrs | `rsid_strip` | Cures Word's "found unreadable content" dialog after transplants. |
| Normalize Apple `textutil` quirks | `normalize_tags` | `w:sz-cs` → `w:szCs`, etc. |
| Notes-kind conversion | `notes_kind`, `notes_merge` | Switch footnotes ↔ endnotes (part, rels, content-types, body refs). With `--merge` also in documents that have both kinds; without it these stay as they are. The notes get the styles for their new kind, such as "endnote text", if the document has them, as in Word. |
| Quotation-mark unifier | `quote_style` | Normalize all quotes to one national style — German `„…“`, English `“…”`, French `« … »`, Swiss `«…»`, inward German guillemets `»…«` — across body, notes, headers and footers, preserving apostrophes. |
| Footnote-reference injection | `note_injection` | Given inline `[N]` markers, split runs and append `<w:footnote>` entries. Note text is parsed as light inline markdown — `*italic*`, `**bold**`, `[label](url)` and bare URLs become real runs / hyperlinks. |
| Body transplant | `transplant` | Clone a blueprint package, swap in source paragraphs, preserve sectPr / formatting / footnotes. |
| Run-level paragraph IO | `paragraph_runs` | Extract each `<w:r>` with verbatim `<w:rPr>` bytes for downstream reformatting. |
| Text-only paragraph IO | `paragraph_text` | Light flavour for plain-text round-trips (collapses runs into one). |
| Style mapping | `style_mapper` | Multilingual heading classifier + blueprint-driven pStyle remapping. |
| Heading inference | `heading_inference` | Detect H1/H2/H3 from font-size clusters when explicit styles aren't set. |
| Strip cosmetic paragraph bold | `strip_paragraph_bold` | Remove whole-paragraph bold inherited from RTF→md conversion. |
| Text-anchored editing steps | `steps` | `apply-steps`: format a word/sentence (runs split, rPr in schema order), paragraph layout, replace, Word-style heading apply, insert/delete paragraphs, section margins — the quds/Word-compatible vocabulary of [`scripts/wordsteer`](scripts/wordsteer). |
| Lossless XML tree | `xml_tree` | Random-access edits that re-serialise untouched content byte-identically. |
| Validity check | `check` | 7-axis cargo-clean diagnostic (XML parse, rsid, paraId, rels, body shape, bookmarks, rIds). |
| Notes consistency | `notes_check` | Missing / duplicate notes (issues); unreferenced, empty notes and leftover inline `[N]` markers (warnings). |
| German typography | `typography` | DIN 5008 / Duden no-break spaces, en dashes, ellipsis — run formatting kept, fields / hyperlinks / code untouched. |
| Sanitize | `sanitize` | Remove comments, accept/reject tracked changes, strip personal metadata and rsids, in all parts of the document. Also goes: the preview picture, the data source of a form letter, authors in headers and building blocks. What fields or reference managers need stays, and a warning names it. |
| Translate in place | `story`, `chart_data`, `drawing` | Replace the text of the paragraphs in the body, notes, headers, comments, charts and SmartArt, and keep links, images, fields and marks at the matching place. The base of `crisp-translate`. |
| Emphasis | `emphasis` | Which words of a paragraph are bold, italic, underlined, highlighted or colored, and the same for another paragraph with this text. |
| Links | `links` | Which words of a paragraph lead where, and the same for another paragraph with this text. |
| Versions | `versions` | Which parts of two versions of a document belong together. |

## LLM provider matrix (`crisp-docx-llm`)

Every provider implements the same `Provider::translate(text, src_lang, tgt_lang, opts)` trait. The `LlmTranslator` orchestrator falls back through the chain on failure, so you can mix offline NMT, local Ollama, and cloud APIs.

| Provider | Wire format | Default base URL | Env key |
|---|---|---|---|
| OpenAI | Chat Completions | `https://api.openai.com/v1` | `OPENAI_API_KEY` |
| Anthropic | Messages | `https://api.anthropic.com/v1` | `ANTHROPIC_API_KEY` |
| Ollama (local) | `/api/generate` | `http://localhost:11434/api` | — |
| Groq | OpenAI-compat | `https://api.groq.com/openai/v1` | `GROQ_API_KEY` |
| OpenRouter | OpenAI-compat | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` |
| Together | OpenAI-compat | `https://api.together.xyz/v1` | `TOGETHER_API_KEY` |
| Cerebras | OpenAI-compat | `https://api.cerebras.ai/v1` | `CEREBRAS_API_KEY` |
| Mistral | OpenAI-compat | `https://api.mistral.ai/v1` | `MISTRAL_API_KEY` |
| Nebius | OpenAI-compat | `https://api.studio.nebius.ai/v1` | `NEBIUS_API_KEY` |
| Scaleway | OpenAI-compat | `https://api.scaleway.ai/v1` | `SCALEWAY_API_KEY` |
| Poe | OpenAI-compat | `https://api.poe.com/v1` | `POE_API_KEY` |
| Google (Gemini) | OpenAI-compat | `https://generativelanguage.googleapis.com/v1beta/openai` | `GOOGLEAI_API_KEY` |
| **CrispASR NMT** | offline (GGUF) | n/a — runs in-process | — |

Live-verified end-to-end translation pairs (May 2026):

- ✅ Groq, OpenRouter, Together, Nebius, Scaleway: "Der Hund schläft." from "The dog is sleeping."
- ✅ CrispASR m2m100-418m-q8_0: "Der Hund schläft.", round-trip EN↔DE via offline GGML

## Install

The [releases](https://github.com/CrispStrobe/crisp-docx/releases) have

- `crisp-docx` for Linux, macOS and Windows,
- `crisp-translate-full`, with alignment and offline translation, for Linux and macOS on
  Apple processors. Keep its `lib` folder next to the program.
- Python wheels for 3.10 to 3.12: `pip install` the file for your system.

The Linux files need glibc 2.35 or newer (Ubuntu 22.04, Debian 12).

From source, `crisp-docx` needs one command:

```bash
cargo install --git https://github.com/CrispStrobe/crisp-docx crisp-docx-cli
```

For `crisp-translate`, clone the two sister projects as well, since Cargo reads their
manifests even for a build that does not use them:

```bash
git clone --depth 1 https://github.com/CrispStrobe/crisp-docx
git clone --depth 1 https://github.com/CrispStrobe/CrispEmbed
git clone --depth 1 https://github.com/CrispStrobe/CrispASR
cd crisp-docx
cargo install --path crates/crisp-translate-cli    # with LLM services
```

For [formatted words](#bold-and-italic-words-at-the-right-place) add `--features align`, for
[offline translation](#offline-with-an-nmt-model) `--features nmt`, for both
`--features full`. These compile C++ and need CMake, a C++17 compiler and the submodules
(`git clone --recurse-submodules`).

## Quickstart

### Pure CLI (no LLM keys needed, OOXML surgery only)

```bash
crisp-docx clean broken.docx
crisp-docx notes-kind paper.docx --to endnotes          # --merge if it has footnotes and endnotes
crisp-docx normalize-quotes paper.docx --style german   # english/french/swiss/german-guillemets
crisp-docx check paper.docx        # 7-axis validity report
crisp-docx analyze paper.docx      # blueprint metadata
crisp-docx transplant blueprint.docx source.docx -o out.docx

# Turn inline [N] markers into real footnotes from a {"N": "text"} map.
# Note text may use light markdown (*italic*, **bold**, [label](url)).
crisp-docx inject-footnotes paper.docx --notes notes.json -o out.docx

# German typesetting: "z. B." gets a narrow NBSP, "S. 12", "§ 3",
# "10 km", "5 %" get NBSPs, "1990-1995" → "1990–1995", " - " → " – ",
# "..." → "…". Every rule can be switched off (--no-ranges, …).
crisp-docx typography paper.docx --lang de -o out.docx

# Remove comments, accept (or reject) all tracked changes, strip
# author/company metadata and rsids. --all = all four. "not removed: ..."
# names what had to stay; --dry-run only reports.
crisp-docx sanitize paper.docx --comments --revisions accept --metadata --rsids -o out.docx

# Footnote/endnote consistency (also part of `check`).
crisp-docx notes-check paper.docx

# Several steps in one pass (load once, save once, check at the end).
crisp-docx pipeline paper.docx --preset german -o out.docx
crisp-docx pipeline paper.docx --preset german --blueprint house-style.docx -o out.docx
crisp-docx pipeline paper.docx --recipe recipe.json -o out.docx
```

Without `-o`, the single-purpose commands keep their historical behaviour
of editing the input in place; `pipeline` always needs `-o` (or
`--dry-run`) and never overwrites the input.

### Pipelines and presets

`--preset german` runs `clean` → `infer-headings` (applies Word's
built-in heading styles to bold, larger-than-body paragraphs; table cells
are skipped) → `strip-paragraph-bold` → `normalize-quotes` (german) →
`typography` (de), plus a final `transplant` into `--blueprint` when given.
A recipe is a JSON list of stages (or `{"stages": [...]}`, at most 32):

```json
[
  {"op": "clean", "normalize_tags": true},
  {"op": "infer-headings"},
  {"op": "strip-paragraph-bold"},
  {"op": "normalize-quotes", "style": "german", "skip_singles": false},
  {"op": "inject-footnotes", "notes": {"1": "Siehe *Kant*, S. 12."}},
  {"op": "notes-kind", "to": "endnotes"},
  {"op": "typography", "lang": "de", "rules": {"percent_space": true}, "abbreviation_space": "narrow"},
  {"op": "sanitize", "comments": true, "revisions": "accept", "metadata": true, "rsids": true},
  {"op": "transplant", "blueprint": "house-style.docx"},
  {"op": "check"}
]
```

`inject-footnotes` also takes `"notes_file": "notes.json"`; typography
rules are `abbreviations`, `abbrev_numbers`, `units`, `percent_space`
(off by default), `ranges`, `spaced_dashes`, `ellipsis`. After the last
stage the document is checked; if the pipeline introduced an issue the
input did not have, nothing is written (`check_failed`). Targeted edits
(format one word, replace a sentence) are not pipeline stages — use
`apply-steps`.

### Machine contract (`--json`)

Every subcommand accepts `--json` and then prints exactly one line on
stdout — contract `crisp-docx/1`:

```json
{"ok":true,"contract":"crisp-docx/1","command":"typography","result":{"input":"in.docx","output":"out.docx","lang":"de","counts":{"abbreviations":3,"abbrev_numbers":5,"units":1,"percent_space":0,"ranges":2,"spaced_dashes":1,"ellipsis":0},"total":12,"paragraphs_changed":7,"parts":["word/document.xml"],"rules":{…},"dry_run":false},"warnings":[]}
{"ok":false,"contract":"crisp-docx/1","command":"clean","error":{"code":"output_exists","message":"out.docx exists; pass --force to replace it","detail":{"path":"out.docx"}},"warnings":[]}
```

With `--json`, writing commands require `-o`, never write over an input
(`output_is_input`, even with `--force`) and replace an existing output
only with `--force` (`output_exists`). `crisp-docx version --json` lists
the commands, pipeline ops, presets and typography rules.

| Exit | Error codes |
|---|---|
| 0 | — |
| 64 | `usage`, `output_required` |
| 65 | `not_docx`, `corrupt_package`, `check_failed` |
| 66 | `missing_input` |
| 67 | `invalid_steps`, `step_failed`, `invalid_recipe`, `invalid_notes` |
| 70 | `internal` |
| 73 | `output_exists`, `output_is_input`, `output_write_failed` |
| 75 | `limit_exceeded` (`--max-input-mb`, default 100; 1 GiB unpacked; 20 000 entries; 32 stages) |

The exit codes are the same without `--json`, except that a failed
`check` keeps its historical status 1. `check` results list issues as
`[{"check": "rel_targets", "message": "…"}]` (check ids `xml_parse`,
`rsids`, `para_ids`, `rel_targets`, `body_structure`, `bookmark_ids`,
`inline_rids`, `notes`) and include the full `notes` report.

### Markdown → docx with real footnotes

Source markdown that cites footnotes as bare `[N]` markers plus a trailing
`[N] text` block (instead of pandoc's `[^N]` / `[^N]:` syntax) won't footnote
correctly through pandoc alone. `scripts/md-footnotes-to-docx.py` rewrites that
convention into pandoc footnote syntax and runs pandoc, producing page-bottom
Word **footnotes** (not endnotes) with note formatting preserved:

```bash
scripts/md-footnotes-to-docx.py paper.md -o paper.docx
scripts/md-footnotes-to-docx.py paper.md --reference-doc house-style.docx
```

Requires `pandoc` on `PATH`. Only purely-numeric `[N]` markers with a matching
definition are converted; markers like `[S2]` or `[Author]` are left alone.

### Document translation

`crisp-translate` translates a whole document and writes a new one. On this page:
[services](#with-a-cloud-llm) · [offline](#offline-with-an-nmt-model) ·
[what is kept](#what-is-translated-and-what-is-kept) ·
[formatting](#bold-and-italic-words-at-the-right-place) ·
[new versions](#a-new-version-of-a-translated-document) ·
[terms](#terms-with-a-fixed-translation) · [direction](#spelling-hyphenation-and-direction) ·
[failures](#failures-checks-and-continuing)

#### With a cloud LLM

```bash
export GROQ_API_KEY=…
crisp-translate input.docx -o out.docx \
    --source-lang English --target-lang German \
    --provider groq
```

Without `--provider`, every provider whose API key is set is used, in this order:
Groq, Cerebras, OpenAI, Anthropic, Together, OpenRouter, Nebius, Scaleway, Mistral,
Poe, Google. The later ones only get what the earlier ones fail at. A local Ollama
has to be named.

`--base-url` leads to another server, such as Ollama on another machine or LM Studio,
llama.cpp and vLLM, which speak the protocol of OpenAI. No key is needed then; if
`OPENAI_API_KEY` is set, it is sent to that server.

```bash
crisp-translate input.docx -o out.docx --target-lang German \
    --provider openai --base-url http://localhost:1234/v1 --model qwen3-8b
```

`--concurrency 4` (default) translates four paragraphs in parallel.

#### Offline, with an NMT model

```bash
# In crisp-docx/translate. Compiles CrispASR, but not CrispEmbed.
cargo build --release -p crisp-translate-cli --features nmt
./target/release/crisp-translate input.docx -o out.docx \
    --target-lang German \
    --provider nmt \
    --model /path/to/m2m100-418m-q8_0.gguf
```

These models translate one sentence at a time, without the sentences around it, so a
language model translates connected text better.

#### What is translated and what is kept

The main text, tables, text boxes, footnotes, endnotes, headers, footers, comments,
charts, SmartArt and the descriptions of images and tables are translated. Text in images
stays as it is.

- **Kept at the matching place:** hyperlinks, images, footnote, endnote and comment marks,
  formulas, fields such as page references, page breaks, bookmarks, content controls,
  tabs and tracked changes. Without `--preserve-formatting` the place is an estimate from
  names, numbers, sentence ends and word counts, so a link or note mark can sit a few
  words off. A field without a counterpart in the translation keeps its old text.
- **Numbers alone,** as in table cells, are converted without the model: `1,234.5` becomes
  `1.234,5` in German. A cell with a section number such as `1.2` becomes `1,2`, too.
- **Charts:** the names of series and categories are also translated in the workbook
  behind the chart, so that they stay when someone edits the data. A workbook with formulas
  that contain texts or names of columns, with pivot tables or in another format than
  `.xlsx` stays in the source language.
- **Cover pages:** a title that comes from the properties of the file is translated there,
  too; Word would otherwise put the old one back.

`--skip-notes` leaves footnotes and endnotes in the source language, for example if they
are mostly references. `--skip-comments` does the same for comments, which are then not
sent to the provider.

#### Bold and italic words at the right place

```bash
# In crisp-docx/translate: cloud LLM (Groq) + format-preservation alignment encoder
cargo build --release -p crisp-translate-cli --features align
./target/release/crisp-translate input.docx -o out.docx \
    --target-lang German \
    --provider groq \
    --preserve-formatting \
    --align-model /path/to/awesome-align-co-q8_0.gguf

# Or, fully offline: NMT + alignment together
cargo build --release -p crisp-translate-cli --features full
./target/release/crisp-translate input.docx -o out.docx \
    --target-lang German \
    --provider nmt \
    --model /path/to/m2m100-418m-q8_0.gguf \
    --preserve-formatting \
    --align-model /path/to/awesome-align-co-q8_0.gguf
```

`--preserve-formatting` keeps bold, italic and otherwise formatted words within a paragraph by aligning source and target words via a multilingual encoder, then redistributing the source runs' `<w:rPr>` onto the matching target text. Without the flag each paragraph is formatted evenly.

`--align-model` takes two kinds of GGUF. A word aligner made from `awesome-align-with-co` places formatting best; [download it ready to use](https://huggingface.co/cstr/awesome-align-co-GGUF) or [convert it yourself](https://github.com/CrispStrobe/CrispEmbed/blob/main/docs/word-alignment.md). General multilingual encoders such as `paraphrase-multilingual-MiniLM-L12-v2` work, too. `granite-embedding-97m-multilingual-r2` works too, but placed formatting slightly worse than MiniLM in our test. Decoder models do not work here.

On 469 French-English and Romanian-English sentences with one formatted span each, the character-level F1 of the formatted span was 81 with awesome-align and 77 with MiniLM. The previous aligner reached 70 with MiniLM.

For Chinese and Japanese take awesome-align. Three paragraphs of 100 to 140 words with one
word in twelve bold (24 to 46 bold words per cell, so a rough guide):

| Languages | awesome-align: right / missing | MiniLM: right / missing |
|---|---|---|
| English to French | 83 % / 8 % | 92 % / 16 % |
| Romanian to English | 89 % / 20 % | 78 % / 15 % |
| Chinese to English | 82 % / 6 % | 52 % / 27 % |
| Japanese to English | 73 % / 47 % | 38 % / 75 % |

"Right" is the share of bold words in the translation that should be bold, "missing" the
share of those that should be bold and are not. Check Japanese documents by eye.

#### A new version of a translated document

For a new version of a document that is translated already, name the earlier version and
its translation:

```bash
crisp-translate report-v2.docx -o report-v2-de.docx --target-lang de \
    --previous report-v1.docx report-v1-de.docx
```

Paragraphs that have not changed keep their translation, also if someone has corrected
it, and are not sent to the provider. Add `--dry-run` to see what would be.

A paragraph that has changed a little is sent together with its earlier version and
translation, so that the model can keep the words. In eight changed paragraphs of a
report with 15 corrections, a 4B model kept 14 of them, and 3 without the earlier
version. Sentences that have not changed get their earlier translation back if each has
one of its own. A warning names paragraphs that have the same translation as before
although the source has changed. An offline NMT model does not use the earlier version.

In paragraphs that have not changed, words that someone made bold, italic, underlined,
struck through, highlighted or colored stay so if the source paragraph is formatted as
before. The same goes for links that someone added, removed, moved to other words or led
to another page, for example the one in the other language, as long as the links of the
source paragraph are the same as before. If all links of a paragraph are missing, or one
leads to a bookmark that the new version does not have, its links come from the source.
So do links by fields, fonts and all else.

If paragraphs were added to the translation or removed from it, the ids that Word gives to
paragraphs show which belong together, or else numbers, names, length and punctuation.
Where that is not clear, a warning says for how many paragraphs no translation was found,
and these are translated again.

#### Terms with a fixed translation

`--glossary terms.tsv` fixes the translation of terms, which a model otherwise calls one
thing in one paragraph and another in the next. The file has one term per line, a tab
or `=`, and its translation; a term alone stays as it is, and lines with `#` are comments:

```
capability approach	Befähigungsansatz
housing	Wohnen
Re-InVEST
```

A term counts where it stands as a whole word, so list the plural too if it matters.
The model gets the terms of each paragraph and may change their endings. If it does not
use one, it is asked once more, and a warning names the paragraphs where it still does
not. A text that is nothing but a term is translated without the model, also with an
offline NMT model, which cannot use the glossary for more.

#### Spelling, hyphenation and direction

The translated text is marked as the target language, so that Word checks its spelling
and hyphenates by the right rules. Text marked as a third language keeps its mark. Choose
a variant with `--target-lang de-AT`, or with `--target-locale de-CH` if the language has
a name such as "Swiss German".

Translations into Arabic, Hebrew, Persian, Urdu and other languages written from right to
left also turn the paragraphs, the order of table columns and the pages; translations out
of them turn it back. Names and addresses in Latin letters keep their direction.

#### Failures, checks and continuing

Rate limits, overload and lost connections are retried for up to about a minute,
or as long as the server asks for, before a paragraph counts as failed. With
several providers the next one takes over sooner. An answer that is cut off at
the token limit, refused or empty also counts as failed. So does one that is
much too long for its source, as when a small model answers a one-word table cell
with "Please provide the text"; the model gets a second try first. So does
running text that comes back in the source language. If it does again, it is kept, and
a warning names the paragraph. The same goes for a paragraph with a single sentence in the
source language; if that is a quotation, ignore the warning.
What a model writes around the translation ("Here is the translation:", notes, quotation
marks) is removed if the source has nothing like it. If other lines are left that the
source does not have, the model is asked again, and then a warning names the paragraph.

Warnings show how a paragraph begins in the output, so that you can search for it in Word:

```text
warning: 1 translation(s) contain a sentence in the source language:
  017 “Der Rat tagte am Dienstag im Rathaus der Stadt und …”
```

A failed paragraph
keeps its source text. After five failures in a row that are not about the text itself,
the rest is not tried.

A warning also names paragraphs whose numbers differ from the source, e.g. "lacks 500".
Check these: a converted unit is flagged like a mistake. Numbers of two digits count
only if another one takes their place, since "12" may become "twelve". Single digits
are not compared.

A translation probably lacks a sentence if it has fewer sentences than the source and is
clearly shorter than usual in this document. A language model is then asked once more. If
that does not help, a warning names the paragraph. In a test this found about
70 % of the paragraphs with a sentence taken out, and named less than 1 % of the complete ones.

Finished translations are saved in `out.docx.progress.jsonl` during the run. If the
run is interrupted or incomplete, run the same command again, also with another
provider: only what is missing is translated. The file is deleted when all is done.

Exit codes: 0 done, 1 error and no output (also if nothing could
be translated), 2 wrong arguments, 3 output written but some paragraphs are not
translated.

### Python bindings

```bash
pip install crisp-docx          # once published
# — or from source:
pip install maturin
maturin develop --release --manifest-path crates/crisp-docx-py/Cargo.toml
```

```python
from crisp_docx import (
    NotesKind, check_notes, check_package, convert_notes_kind,
    sanitize, strip_rsids, typography,
)

strip_rsids("paper.docx")                              # in place without output=
convert_notes_kind("paper.docx", NotesKind.Endnotes)   # merge=True if it has both kinds

counts = typography("paper.docx", output="typeset.docx", ranges=False)
report = sanitize("typeset.docx", output="clean.docx",
                  comments=True, revisions="accept", metadata=True)
print(report["kept"])                                  # what could not be removed
print(check_notes("clean.docx")["warnings"])
ok, good, issues = check_package("clean.docx")
```

Also there: `normalize_tags`, `inject_footnotes`, `transplant_body`, `strip_paragraph_bold`,
`clean_runs`, `analyze_blueprint`, `apply_style_mapping` and `infer_heading_levels`.
Translation is only in the command line tool and the Rust crates.

## Build matrix

```bash
# Fast, no C++ deps, OOXML-only; needs no other repository
cargo build --workspace

# The translation crates have a workspace of their own. Fast without features
cd translate
cargo build --workspace

# Features of `crisp-translate-cli`; they are independent:
cargo build -p crisp-translate-cli --features nmt    # CrispASR (offline NMT)
cargo build -p crisp-translate-cli --features align  # CrispEmbed (word alignment for format-preservation)
cargo build -p crisp-translate-cli --features full   # both
```

CrispEmbed and CrispASR are sibling-repo path deps; clone both next to this repo to build anything in `translate`. See `.github/workflows/ci.yml` for the CI checkout pattern.

## Testing

```bash
cargo test --workspace --exclude crisp-docx-py
(cd translate && cargo test --workspace)
# 444 tests passing together (December 2026)
```

CI runs them on Linux and Windows for every pull request, and on macOS as well after a
merge to `main`.

Live-integration tests for the LLM providers are env-gated. Set
`CRISP_DOCX_LLM_LIVE_<PROVIDER>=1` + the corresponding API key to
exercise the real wire:

```bash
cd translate
CRISP_DOCX_LLM_LIVE_GROQ=1 GROQ_API_KEY=… \
    cargo test -p crisp-docx-llm --test live live_groq -- --nocapture
```

The parity harness (`crates/crisp-docx-core/tests/parity.rs`) runs each
ported primitive side-by-side against the original Python implementation
when both `CrispTranslator/` and a Python interpreter are available; CI
auto-skips when they aren't.

## Status / Development

See [`PARITY.md`](./PARITY.md) for the Python ↔ Rust per-primitive
status ledger, [`PLAN.md`](./PLAN.md) for the phased execution
roadmap, and [`PUBLISH.md`](./PUBLISH.md) for the crates.io / PyPI
release checklist.

## License

GNU Affero General Public License v3.0 or later. See [`LICENSE`](./LICENSE).
