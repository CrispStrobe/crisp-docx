# Changelog

All notable changes land here. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
versioning: [SemVer](https://semver.org/).

## [Unreleased]

### Changed
- `crisp-translate`: warnings show how each paragraph begins, not only its number.

### Fixed
- Comments of the model, such as "Here is the translation:" or "Note: …", and quotation
  marks or asterisks around the whole answer no longer end up in the document. Other lines
  that the source does not have lead to a second try, and to a warning if they come again.

## [0.2.0] — 2026-12-26

### Fixed
- Offline translation: a sentence that ends with a word of two letters, such as "it", goes
  to the model on its own as well.
- Offline translation (m2m100, WMT21, MADLAD) lost sentences of longer paragraphs without a
  warning. These models know single sentences only and get them one at a time now.
- The thoughts that local reasoning models put before their answer, such as
  `<think>…</think>`, no longer end up in the document.
- The `crisp-translate-full` download did not start, because the CrispEmbed and CrispASR
  libraries were missing. They are in its `lib` folder now, and the release job starts each
  program before it uploads it. It also runs on processors other than that of the build
  machine, and on Linux with glibc 2.35 or newer.
- Python: `NotesKind` has the name that the README always gave it. `PyNotesKind` still works.

### Changed
- `crisp-docx-align`, `crisp-docx-llm` and `crisp-translate-cli` have a workspace of their
  own in `translate/`: run cargo there to build them. Everything else no longer needs
  CrispEmbed and CrispASR next to the repository, so
  `cargo install --git https://github.com/CrispStrobe/crisp-docx crisp-docx-cli` works.
- Converted notes get the styles for their new kind ("endnote text", "endnote reference" and
  so on) if the document has them, as Word does it. So far they kept those of the old kind.

### Added
- `crisp-translate` asks the model again if a translation probably lacks a sentence, and
  names the paragraph in a warning if it still does.
- The same for a single sentence that is left in the source language. Until now only whole
  paragraphs counted, and Chinese and Japanese ones only from 40 characters.
- `crisp-translate --base-url`: another server for the provider, such as Ollama on another
  machine, LM Studio, llama.cpp or vLLM. In `crisp-docx-llm`, providers with the protocol of
  OpenAI need no API key if they have a `base_url`.
- `crisp-translate --previous` keeps words that someone made bold, italic, underlined,
  struck through, highlighted or colored in the translation, as long as the formatting of the
  source paragraph is the same as before (core `Emphasis`, `Story::set_emphasis`).
- `crisp-translate --previous` also keeps links that someone added, removed, moved or led to
  another page (core `Links`, `Story::links`, `Story::set_links`).
- **`notes-kind --merge`** (core `merge_notes_kind`, also in pipelines and Python):
  converts documents that have footnotes and endnotes. The notes get new ids and keep
  their formatting, links and images.
- **`Story`** (core): replace the text of the paragraphs in a part of the
  package and keep everything else in place, given links between words.
  `estimate_links` and `word_ranges` (align) supply such links without a model.
- **`crisp-translate` continues an interrupted or incomplete run** instead of
  translating everything again. Finished translations are kept next to the output
  until all is done. An output folder that cannot be written to is noticed before
  the first request.
- `crisp-translate` also translates footnotes, endnotes, headers and footers.
- `crisp-translate` also translates the text in charts and SmartArt
  (`Story::drawing_parts` in core), the workbooks behind charts (`update_chart_data`),
  the descriptions of images and tables, and the hints in content controls.
- `crisp-translate --previous SOURCE TRANSLATION` translates a new version of a
  document. Unchanged paragraphs keep their translation with all corrections and are
  not sent to the provider. Those with small changes are sent with their earlier
  version and its translation (`translate_changed_text` in llm), so that the model can
  keep the words. `matching_parts` and `Story::paragraph_ids` (core) help to
  compare two versions.
- `crisp-translate` also translates comments. `--skip-comments` leaves them out.
- `crisp-translate` updates the data that content controls show
  (`update_bound_text` in core). Word otherwise put the old title back onto a cover
  page when it opened the translation. A title in the file properties that is also
  in the text is translated (`translate_title`).
- `crisp-translate` warns if it finds no text in a document.
- `crisp-translate --glossary FILE` fixes the translation of terms; `Glossary` and
  `TranslateOptions::glossary` (llm) do so for other programs. If the glossary
  changes, a continued run translates only the paragraphs with changed terms again.
- `crisp-translate --skip-notes` leaves footnotes and endnotes in the source
  language.
- `crisp-translate` changes the writing direction for translations into and out of
  Arabic, Hebrew, Persian, Urdu and other right-to-left languages
  (`set_direction` in core): paragraphs, characters, table columns and sections.
- `crisp-translate` accepts languages with a region, such as `de-AT`.
- `crisp-translate` sends equal paragraphs to the model only once.
- **Machine contract `crisp-docx/1`**: global `--json` on every subcommand
  prints one envelope line — `{"ok":true,"contract":"crisp-docx/1","command",…,"result",…,"warnings":[…]}`
  or `{"ok":false,…,"error":{"code","message","detail"}}`. Stable exit
  codes with and without `--json`: 64 usage, 65 `not_docx` /
  `corrupt_package` / `check_failed`, 66 `missing_input`, 67
  `invalid_steps` / `step_failed` / `invalid_recipe` / `invalid_notes`, 73
  `output_exists` / `output_is_input` / `output_required` (64) /
  `output_write_failed`, 75 `limit_exceeded`, 70 `internal`. With `--json`
  a writing command needs an explicit `-o`, never writes over an input and
  replaces an existing output only with `--force`. Inputs are capped
  (`--max-input-mb`, default 100; 1 GiB unpacked; 20 000 zip entries).
  Results carry counts; `check` issues come back as `[{check, message}]`
  (core: `CheckReport::findings`).
- **`version`** subcommand: version, contract id, commands, pipeline ops,
  presets and typography rules.
- **`pipeline`** subcommand: load once, run stages in memory, check, save
  once. Stages: `clean`, `infer-headings`, `strip-paragraph-bold`,
  `normalize-quotes`, `inject-footnotes`, `notes-kind`, `typography`,
  `sanitize`, `transplant`, `check`, from a JSON `--recipe FILE|-` or the
  `--preset german` (clean → infer-headings → strip-paragraph-bold →
  normalize-quotes german → typography de, + transplant with
  `--blueprint`). A result that fails a check the input passed is not
  written.
- **German typography** (core `typography_in_package` / `typeset_text`,
  CLI `typography --lang de`): no-break spaces in "z. B." (narrow),
  "S. 12", "§ 3", "10 km", "5 %"; en dashes in numeric ranges and spaced
  dashes; "…". Run formatting preserved; patterns split across runs are
  found; fields, hyperlinks, code and URL-like tokens are never touched;
  ISBNs, phone numbers, dates and compounds keep their hyphen. Each rule
  can be switched off and is counted.
- **`sanitize`** (core `sanitize`): remove comments (anchors, parts, rels,
  content types), accept or reject all tracked changes (runs, moves,
  property changes, paragraph marks, table rows), remove personal
  metadata (creator, lastModifiedBy, Company, Manager, Template, attached
  template, people.xml) and rsids.
- **`notes-check`** (core `check_notes`, also part of `check` as check id
  `notes`): references to missing notes and duplicate ids are issues;
  unreferenced, multiply referenced and empty notes and inline `[N]` /
  `[^N]` markers left in the text are warnings.
- core: `apply_headings_in_place` — apply inferred headings to the
  document itself with Word's built-in heading styles (table cells skipped).
- Python: `typography()`, `sanitize()`, `check_notes()`.
- core: `steps` — text-anchored editing steps on the main story
  (`runFormat`, `paragraphFormat`, `replaceText`, `heading`,
  `paragraphInsert`, `paragraphDelete`, `sectionFormat`). Runs are split at
  character offsets, properties are inserted in CT_RPr/CT_PPr order, heading
  apply mirrors Word (clears direct paragraph formatting and majority
  character formatting; adds Word 365's built-in heading style if missing).
- core: `xml_tree` — lossless random-access XML tree for surgical edits.
- cli: `apply-steps IN STEPS.json OUT` and `paragraphs IN`.
- scripts/wordsteer: one recipe vocabulary for Word (AppleScript), quds,
  crisp-docx and the legacy .doc parser, plus corpus round-trip and task
  audits with a semantic comparator.
- **Quotation-mark unifier** (`crisp-docx-core` module `quote_style` + `crisp-docx normalize-quotes` CLI): rewrites every quotation mark across `document.xml` / `footnotes.xml` / `endnotes.xml` to one national style — German `„…“`, English `“…”`, French `« … »` (narrow no-break inner spacing), Swiss `«…»` (no spacing), and inward German guillemets `»…«` / `›…‹` (the reverse of French — `--style german-guillemets`, aliases `inverse` / `reversed`). Open vs. close is inferred from context (not the ambiguous glyph) and threaded across runs; apostrophes (`l'homme`, `Cusanus'`) are preserved; `--skip-singles` limits it to double quotes. Converting away from French strips guillemet inner spacing.
- **Formatting-aware footnote injection**: `inject_footnotes` now parses note text as light inline markdown (new `crisp-docx-core` module `inline_md`). `*italic*` / `**bold**` become real `<w:i/>` / `<w:b/>` runs, and `[label](url)` / angle / bare URLs become `<w:hyperlink>`s backed by a generated `word/_rels/footnotes.xml.rels` — previously the note body was emitted as one literal `<w:t>`, so the markdown reached Word verbatim. Underscores are left literal by design.
- `scripts/md-footnotes-to-docx.py` — convert markdown that uses bare `[N]` / `[N] text` footnotes (not pandoc `[^N]`) into a `.docx` with real page-bottom Word footnotes, preserving inline note formatting via pandoc.
- `LlmTranslator::translate_batch_bounded(texts, src, tgt, concurrency)` — order-preserving bounded fan-out. Use this over `translate_batch` when you care about input/output index alignment (every caller does, in practice).
- `Language` struct with `name` + `code` fields. Parses from either a human-readable name (`"German"`) or an ISO-639-1 code (`"de"`); unknown inputs pass through. LLM-backed providers consume `.name` in prompts; NMT backends consume `.code` against the model. Replaces the free-form `&str` lang args at the `Provider::translate` trait boundary.
- `crisp-translate-cli`: split `--features align` into independent `align` (CrispEmbed encoder) + `nmt` (CrispASR offline NMT) + `full` (both). Users can build only what they need.

### Changed
- **`crisp-docx-align` uses CrispEmbed's `align_words`**, a port of
  awesome-align and SimAlign, in place of its own extraction over final-layer
  embeddings. `align_texts` and `translate_runs` take `&WordAlignOptions`
  instead of `Strategy`, which is gone; `WordAlignOptions::default()` replaces
  `Strategy::Itermax { min_sim: 0.3 }`. `TextAlignment` has the words as strings
  and the links, no tokens; `Error::Untokenizable` is now `Error::NoWords`.
  Needs a CrispEmbed with `align_words` (newer than 0.17.21). LFM2 and
  UltraBERT can no longer align. Paragraphs of several sentences are aligned
  part by part, so long ones keep their formatting to the end.
- `crisp-translate --preserve-formatting` loads and tries the alignment model
  before it translates.
- CLI errors exit with the sysexits codes above instead of 1 (a failed
  `check` without `--json` still exits 1).
- Releases publish `SHA256SUMS` (was `sha256sums.txt`); CI cancels
  superseded runs, skips docs-only changes and builds one Python per OS
  for PR wheels.

### Fixed
- `sanitize` works on all parts: headers, footers, building blocks, and comments under
  unusual names. It removes the lists of editing sessions, the preview picture and the
  data source of a form letter with its local path, too.
- `sanitize --metadata` names what stays and may say something about people: document
  properties of other programs, the base address of links, embedded files.
- `clean`, `normalize-quotes` and `typography` include headers and footers.
- `check` accepts absolute targets with `..`.
- `notes-kind` said "converted" for a document with footnotes and endnotes, though it
  left it as it was. It now says so, and `references_converted` counts what was done.
- After a conversion of notes, `word/settings.xml` no longer lists separators of the
  part that is gone.
- `convert_notes_kind` keeps styles, relationships, customized separators and Strict
  OOXML, and converts documents of Word that have an empty part of the other kind.
- `replace_paragraph_texts` and `replace_paragraph_runs` leave unchanged paragraphs as
  they are, byte for byte. A paragraph with links, images, fields or a note in the
  middle is refused instead of losing them; `Story` can change those.
- `crisp-translate` wrote a `.docm` or template under the name `.docx` if told so, which
  Word does not open. It now asks for the right name before it translates.
- Documents whose main text is not `word/document.xml` but, for example,
  `word/document2.xml`, as some versions of Word write it, or in another folder could
  not be opened.
- Documents with another prefix than `w:` for the elements of Word, as some XML tools
  write them, counted as empty.
- Elements nested thousands of levels deep, as in files made for attacks, could crash
  the program. More than 500 levels are an error now.
- A field with a number directly behind a word, such as "Page1", had the number twice
  in the translation.
- New properties of a run, such as the direction or the language, stood after effects
  such as `w14:shadow`, where the schema does not allow them.
- A recorded change of formatting got the same id twice if the translation needs it
  for two runs.
- **A rate limit or a busy server left paragraphs untranslated.** Such requests
  are now retried, for as long as `Retry-After` says or 1, 2, 4 … seconds.
- **Tables of contents lost their tabs in the translation**, because models turn
  them into spaces. The parts between tabs are translated one by one now, so an
  entry also reads like its heading.
- `TranslateOptions::temperature` had no effect on Ollama.
- **Numbers in table cells were written in two ways**, "17,9" and "14.1" in the same
  German column, because the model got each alone. Numbers without words are now
  converted without a model if the formats of both languages are known. Dates and
  whatever else is no plain number stay as they are.
- Labels that differ only in their number, such as "Figure 1.2" and "Figure 1.3",
  get the same word and the same kind of number. A model called one of them
  "Abbildung" and the next "Bild", or wrote "Abbildung 0,1" next to "Abbildung 1.1".
  References in the text, such as "(figure 0.1)", keep the number of their label.
  Captions such as "Table 2: Costs" begin with the same word, too: a model wrote
  "Tableau 1" and "Table 2" in one French document.
- `crisp-translate` warns if a translation lacks a number of its source or has another
  one, and names the paragraph. "1,234.5" and "1.234,5" are the same. Numbers of two
  digits count only if another one takes their place, single digits do not.
- **Caption numbers were doubled**, "1.1.11" instead of "1.1", if chapter and number
  are fields of their own. Numbers written with a comma now work, too.
- Paragraphs that are only a web address are no longer sent to the model, which
  answered that it cannot open it.
- Running text that a model returns untranslated is asked for again with another
  prompt; if it stays the same, a warning names the paragraph.
- **Answers such as "Please provide the text you would like me to translate" went
  into the document** when a small model got a single word. The prompt now marks where
  the text begins and ends, with which such a model translated 18 of 18 table cells
  and headings, not 6. An answer that is much too long for its source is asked for
  once more and then counts as failed.
- **Translations that were cut off at the token limit went into the document.**
  They are errors now, as are refused and empty answers, so the next provider in
  the chain gets a try.
- **`crisp-translate` exited with 0 when paragraphs had failed.** It now exits
  with 3, and with 1 and no output if nothing could be translated.
- `crisp-translate` asked the model to keep the source word order even without
  `--preserve-formatting`. It now asks for a natural translation there.
- **Word marked translated text as misspelled**, because `crisp-translate` left it
  marked as the source language. It is now marked as the target language
  (`set_language` in core, `Language::locale` in llm), or as `--target-locale` says.
- When the service failed for good in the middle of a document, every remaining
  paragraph was still tried. Now the run stops asking after five failures in a row.
- An error message with non-ASCII text could end the run with a panic.
- Anthropic: the default model was retired; it is now `claude-sonnet-5-6`. The
  request no longer has a `temperature`, which current models reject.
- **`crisp-translate` lost everything in a translated paragraph that is not
  text**: hyperlinks, images, endnote and comment marks, formulas and page
  breaks. Fields became plain text, and footnote marks went to the end of the
  paragraph. All of these now move to the matching place in the translation.
- **`crisp-translate` wrote a file that is not valid XML when the document had
  a text box.** Paragraphs in text boxes are now translated on their own.
  `replace_paragraph_texts` and `replace_paragraph_runs` keep the XML valid too,
  but still drop the box.
- **Paragraphs without words were sent to the model**, and its answer replaced
  the image or page break in them. They now stay as they are.
- **With WordPiece models such as mBERT, `--preserve-formatting` could put bold
  and italics on the wrong words or lose them** when source and translation
  differ in punctuation. The aligner counted punctuation as words, the format
  transfer did not. Both now split at the same Unicode word boundaries.
- **`transfer_format_via_words` could drop translated text** at the start of a
  paragraph when no alignment link gave it a format and no default was set.
- **`crisp-translate` emptied a paragraph when the model answered with nothing.**
  It now keeps the source text and warns. A paragraph that cannot be aligned no
  longer ends the run; it gets the format of its longest run.
- `apply-steps` rejected the documented `numbered` key of the `list` op.
- release.yml: the checksum job ran `gh` without a checkout or `GH_REPO`.
- **crisp-translate-cli concurrency bug**: `buffer_unordered` scrambled paragraph order in the output docx. Switched to `buffered(N)` which preserves input order at the same throughput. Surfaced by inspecting v0.2 output vs v0.1 — paragraph #2 in v0.1 was the source's paragraph #4, etc.

### Verified live (May 2026)
- **Format-preserving cloud translation**: Vielfalt cs15.docx via Nebius + paraphrase-multilingual-MiniLM-L12-v2 on the alignment side. 61/61 paragraphs translated in order, italic spans preserved (e.g. paragraph #13's Latin/Greek terms `vera philosophia`, `paidagôgos`).
- **Fully-offline NMT translation**: same docx through `--provider nmt --model m2m100-418m-q8_0.gguf` — 61/61 paragraphs, ~5 min on M1 single-thread, zero network. Output 26 KB; paragraph order verified preserved (src #0 "Pre-modern sources…" → out #0 "Vormoderne Quellen…"). Translation quality varies (418M model is smaller than cloud LLMs) but the pipeline is functional end-to-end.

## [0.1.0] — 2026-05-20

First shippable cut. Workspace went from "scaffold" to "complete LLM
document-translation pipeline" in May 2026.

### Crates published

- **`crisp-docx-core`** — pure-Rust OOXML primitives.
- **`crisp-docx-cli`** — `crisp-docx` binary wrapping core.

Three more crates ship in-tree but are gated `publish = false` until
their upstream ML deps land on crates.io (see [PUBLISH.md](./PUBLISH.md)):

- **`crisp-docx-llm`** — 12-provider LLM client + optional CrispASR NMT.
- **`crisp-docx-align`** — SimAlign-style alignment via CrispEmbed.
- **`crisp-translate-cli`** — `crisp-translate` binary, end-to-end docx translation.

### Added

OOXML core (`crisp-docx-core`):
- `strip_rsids` — drops `w14:paraId`, `w14:textId`, `w:rsidR`, `w:rsidRPr`, `w:rsidDel`, `w:rsidRDefault`, `w:rsidP`, `w:rsidTr`, `w:rsidSect`. Cures Word's "found unreadable content" dialog.
- `normalize_tags` — Apple textutil's `w:sz-cs` → `w:szCs`, etc.
- `convert_notes_kind(pkg, NotesKind)` — switch footnotes ↔ endnotes (part / refs / content-types / rels).
- `inject_footnotes(pkg, notes)` — `[N]` markers → `<w:footnoteReference>` + `<w:footnote>` entries.
- `transplant_body(blueprint, source)` — full pipeline: clean_runs + strip_rsids + footnote format + style mapping + heading inference.
- `extract_paragraph_runs` / `replace_paragraph_runs` — run-granularity IO carrying verbatim `<w:rPr>` bytes.
- `extract_paragraph_texts` / `replace_paragraph_texts` — text-only round-trip (collapse runs into one).
- `classify_style`, `StyleMapper`, `StyleIndex` — multilingual heading classification (English / German / French / Italian / Spanish / Russian / Dutch / Swedish / Polish).
- `analyze_blueprint` — sections + defaults + footnote format introspection.
- `infer_heading_levels` + `apply_heading_inferences` — bold + short-text + font-size clustering.
- `strip_paragraph_bold` — whole-paragraph bold scrub.
- `check_package` — 7-axis validity report (XML parse, rsid, paraId, rels, body shape, bookmark IDs, inline rIds).

CLI (`crisp-docx-cli`):
- Subcommands `clean`, `notes-kind`, `inject-footnotes`, `transplant`, `strip-paragraph-bold`, `analyze`, `infer-headings`, `inspect`, `check`.

PyO3 bindings (`crisp-docx-py`, wheel on PyPI):
- 11 exposed functions covering everything the CLI does.

LLM clients (`crisp-docx-llm`):
- 12 cloud providers: OpenAI, Anthropic, Ollama, Groq, OpenRouter, Together, Cerebras, Mistral, Nebius, Scaleway, Poe, Google (Gemini).
- Offline NMT via CrispASR (m2m100 / wmt21 / madlad / gemma4-e2b) under `--features nmt`.
- `LlmTranslator` orchestrator with fallback chain.
- 12 wiremock unit tests + 12 env-gated live tests.

Alignment (`crisp-docx-align`):
- Pure-Rust SimAlign (argmax / intersection / itermax) over multilingual encoder token embeddings.
- `transfer_format_via_words` — maps source-run formatting onto translated text via word edges. Generic over the format-id type so callers carry OOXML `<w:rPr>` through translation.
- `translate_runs(model, src_runs, translated_text, strategy)` end-to-end convenience.

Translate CLI (`crisp-translate-cli`):
- `crisp-translate <in.docx> -o <out.docx> --target-lang DE` end-to-end.
- `--provider {openai|anthropic|ollama|groq|openrouter|together|cerebras|mistral|nebius|scaleway|poe|google|nmt}`.
- `--preserve-formatting --align-model <gguf>` under `--features align`.
- Auto-picks providers from env keys in cost/latency order.

CI (`.github/workflows/ci.yml`):
- Sibling-clones CrispEmbed and CrispASR so cargo metadata can resolve optional path deps.
- fmt / clippy / test × ubuntu / macos / windows.
- Wheel build × py 3.10 / 3.11 / 3.12.

### Verified live

- Groq, OpenRouter, Together, Nebius, Scaleway all returned "Der Hund schläft." from "The dog is sleeping."
- CrispASR m2m100-418m-q8_0 — EN↔DE round-trips work entirely offline.
- End-to-end translation of the real Vielfalt cs15.docx via Nebius: 61/61 paragraphs translated.

### Fixed (upstream, in CrispTranslator, found via parity port)

- `strip_paragraph_bold` over-stripped spurious `**ô**` / `**ç**` patterns from pandoc's RTF reader.
- `cmd_check` rejected `<w:bookmarkStart>` / `<w:bookmarkEnd>` as direct body children (valid OOXML).
- `cmd_check`'s relationship-target resolver computed wrong base for `_rels/.rels`.
- `cmd_check` crashed with KeyError on docx without optional `word/settings.xml`.

[Unreleased]: https://github.com/CrispStrobe/crisp-docx/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/CrispStrobe/crisp-docx/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/CrispStrobe/crisp-docx/releases/tag/v0.1.0
