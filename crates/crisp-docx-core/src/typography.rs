//! German typesetting conventions (DIN 5008 / Duden) on the text of a
//! docx, without disturbing run formatting.
//!
//! Each rule is conservative, independently switchable and counted:
//!
//! | rule | before | after |
//! |---|---|---|
//! | `abbreviations` | `z. B.`, `d. h.`, `u. a.`, `i. d. R.` | narrow no-break space (U+202F) inside (or U+00A0, see [`TypographyOptions::narrow_abbreviation_space`]) |
//! | `abbrev_numbers` | `S. 12`, `Nr. 5`, `Abs. 2`, `§ 3` | no-break space (U+00A0) before the number |
//! | `units` | `10 km`, `5 %`, `20 °C`, `3 Mio.` | no-break space between number and unit |
//! | `percent_space` (off by default) | `5%` | `5 %` (inserts the DIN 5008 no-break space) |
//! | `ranges` | `1990-1995`, `S. 12-14` | en dash `1990–1995` — never in ISBNs, phone-like numbers, compounds (`3-mal`, `5-fach`) or dates (`2024-01-15`) |
//! | `spaced_dashes` | `Wort - Wort`, `Wort -- Wort` | `Wort – Wort` |
//! | `ellipsis` | `...` | `…` (exactly three dots) |
//!
//! Only spaces that are plain U+0020 are replaced, so text that already
//! uses no-break spaces is left alone and not counted.
//!
//! ## What is never touched
//!
//! * field instructions *and* field results (`w:fldChar` … `w:fldChar`,
//!   `w:fldSimple`), hyperlinks (display text and target), deleted text;
//! * code: paragraphs whose style looks like code (`SourceCode`,
//!   `HTMLPreformatted`, `PlainText`, …) and runs with a code-like
//!   character style (`VerbatimChar`, `HTMLCode`, …) or a monospace font;
//! * tokens that look like URLs, e-mail addresses or paths.
//!
//! Rules see a paragraph's text as one stream across run boundaries, so a
//! pattern split over several runs (`z.` | ` B.`) is still found; the
//! replacement character lands in the run that held the original one,
//! keeping every run's formatting.

use crate::error::Result;
use crate::ns::W;
use crate::package::Package;
use crate::story::Story;
use crate::xml_tree::{escape, unescape, Document, Elem, Node};

const NBSP: char = '\u{00A0}';
const NNBSP: char = '\u{202F}';
const EN_DASH: &str = "\u{2013}";
const ELLIPSIS: &str = "\u{2026}";
/// Stands for anything in the paragraph that is not editable text (tab,
/// break, field, hyperlink, code run, note reference…). Acts as a word
/// boundary and is never edited.
const BARRIER: char = '\u{FFFC}';

/// Which rules to apply. [`Default`] enables everything except
/// `percent_space`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypographyOptions {
    /// Multi-part abbreviations (`z. B.`, `d. h.`, …).
    pub abbreviations: bool,
    /// Abbreviation or `§` followed by a number (`S. 12`, `§ 3`).
    pub abbrev_numbers: bool,
    /// Number + unit (`10 km`, `5 %`).
    pub units: bool,
    /// Insert a no-break space in `5%` → `5 %` (DIN 5008). Off by default
    /// because it adds a character rather than replacing one.
    pub percent_space: bool,
    /// En dash in numeric ranges (`1990–1995`).
    pub ranges: bool,
    /// Spaced hyphen used as a dash (` - ` → ` – `).
    pub spaced_dashes: bool,
    /// `...` → `…`.
    pub ellipsis: bool,
    /// Use the narrow no-break space (U+202F, Duden's recommendation)
    /// inside multi-part abbreviations; `false` uses U+00A0.
    pub narrow_abbreviation_space: bool,
}

impl Default for TypographyOptions {
    fn default() -> Self {
        Self {
            abbreviations: true,
            abbrev_numbers: true,
            units: true,
            percent_space: false,
            ranges: true,
            spaced_dashes: true,
            ellipsis: true,
            narrow_abbreviation_space: true,
        }
    }
}

/// Counts per rule from [`typography_in_package`] / [`typeset_text`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TypographyReport {
    /// Multi-part abbreviations fixed.
    pub abbreviations: usize,
    /// Abbreviation + number spaces fixed.
    pub abbrev_numbers: usize,
    /// Number + unit spaces fixed.
    pub units: usize,
    /// Percent spaces inserted.
    pub percent_space: usize,
    /// Numeric ranges given an en dash.
    pub ranges: usize,
    /// Spaced hyphens turned into en dashes.
    pub spaced_dashes: usize,
    /// Ellipses joined.
    pub ellipses: usize,
    /// Paragraphs with at least one change.
    pub paragraphs_changed: usize,
    /// Parts rewritten.
    pub parts: Vec<String>,
}

impl TypographyReport {
    /// Sum of all rule counts.
    pub fn total(&self) -> usize {
        self.abbreviations
            + self.abbrev_numbers
            + self.units
            + self.percent_space
            + self.ranges
            + self.spaced_dashes
            + self.ellipses
    }
}

/// Apply the rules to a plain string (all of it editable). The test-bed
/// for the rules and handy for callers outside the docx machinery.
pub fn typeset_text(text: &str, opts: &TypographyOptions) -> (String, TypographyReport) {
    let chars: Vec<char> = text.chars().collect();
    let editable = vec![true; chars.len()];
    let mut report = TypographyReport::default();
    let edits = compute_edits(&chars, &editable, opts, &mut report);
    let mut out = String::with_capacity(text.len());
    for (i, c) in chars.iter().enumerate() {
        match &edits[i] {
            Some(s) => out.push_str(s),
            None => out.push(*c),
        }
    }
    (out, report)
}

/// Apply the rules to the main text, notes, headers and footers. Parts without changes are left byte-identical.
pub fn typography_in_package(
    pkg: &mut Package,
    opts: &TypographyOptions,
) -> Result<TypographyReport> {
    let mut report = TypographyReport::default();
    for part in Story::text_parts(pkg)? {
        let part = part.as_str();
        let Some(bytes) = pkg.get_part(part) else {
            continue;
        };
        let mut doc = Document::parse(bytes, part)?;
        let mut w = doc.prefix_for(W).unwrap_or_else(|| b"w".to_vec());
        w.push(b':');
        let before = report.total();
        visit(&mut doc.root, &w, opts, &mut report);
        if report.total() > before {
            pkg.set_part(part, doc.to_bytes());
            report.parts.push(part.to_string());
        }
    }
    Ok(report)
}

// ---------------------------------------------------------------------------
// tree walk

fn local<'a>(e: &'a Elem, w: &[u8]) -> Option<&'a [u8]> {
    e.name.strip_prefix(w)
}

fn name(w: &[u8], local: &str) -> Vec<u8> {
    let mut v = w.to_vec();
    v.extend_from_slice(local.as_bytes());
    v
}

fn visit(e: &mut Elem, w: &[u8], opts: &TypographyOptions, report: &mut TypographyReport) {
    if local(e, w) == Some(b"p") {
        process_paragraph(e, w, opts, report);
    }
    for c in &mut e.children {
        if let Node::Elem(c) = c {
            visit(c, w, opts, report);
        }
    }
}

/// A `w:t` inside the paragraph and where its text sits in the stream.
struct Seg {
    path: Vec<usize>,
    start: usize,
    len: usize,
}

struct Stream<'w> {
    w: &'w [u8],
    chars: Vec<char>,
    editable: Vec<bool>,
    segs: Vec<Seg>,
    /// Open fields (`fldChar begin` without its `end` yet).
    fields: usize,
}

impl Stream<'_> {
    fn barrier(&mut self) {
        if self.chars.last() != Some(&BARRIER) {
            self.chars.push(BARRIER);
            self.editable.push(false);
        }
    }
}

const CODE_PARAGRAPH_STYLES: &[&str] = &["code", "verbatim", "preformatted", "plaintext"];
const CODE_RUN_STYLES: &[&str] = &["code", "verbatim", "typewriter", "keyboard"];
const MONOSPACE_FONTS: &[&str] = &[
    "courier",
    "consolas",
    "menlo",
    "monaco",
    "lucida console",
    "lucida sans typewriter",
    "source code",
    "dejavu sans mono",
    "liberation mono",
    "fira code",
    "fira mono",
    "jetbrains mono",
    "cascadia",
    "roboto mono",
    "ubuntu mono",
    "sf mono",
    "andale mono",
    "noto mono",
    "noto sans mono",
    "pt mono",
    "inconsolata",
    "hack",
    "ocr a",
];

fn val_lower(e: Option<&Elem>, w: &[u8]) -> Option<String> {
    e.and_then(|x| x.attr(&name(w, "val")))
        .map(|v| unescape(v).to_lowercase())
}

fn paragraph_is_code(p: &Elem, w: &[u8]) -> bool {
    let style = val_lower(
        p.child(&name(w, "pPr"))
            .and_then(|ppr| ppr.child(&name(w, "pStyle"))),
        w,
    );
    style.is_some_and(|s| CODE_PARAGRAPH_STYLES.iter().any(|k| s.contains(k)))
}

fn run_is_code(r: &Elem, w: &[u8]) -> bool {
    let Some(rpr) = r.child(&name(w, "rPr")) else {
        return false;
    };
    if val_lower(rpr.child(&name(w, "rStyle")), w)
        .is_some_and(|s| CODE_RUN_STYLES.iter().any(|k| s.contains(k)))
    {
        return true;
    }
    if let Some(fonts) = rpr.child(&name(w, "rFonts")) {
        for attr in ["ascii", "hAnsi"] {
            if let Some(v) = fonts.attr(&name(w, attr)) {
                let f = unescape(v).to_lowercase();
                if MONOSPACE_FONTS.iter().any(|m| f.starts_with(m)) {
                    return true;
                }
            }
        }
    }
    false
}

const TRANSPARENT: &[&str] = &[
    "ins",
    "moveTo",
    "smartTag",
    "customXml",
    "sdt",
    "sdtContent",
    "dir",
    "bdo",
];
const INVISIBLE: &[&str] = &["del", "moveFrom", "pPr"];
/// Paragraph-level markup that is neither text nor a boundary.
const MARKERS: &[&str] = &[
    "bookmarkStart",
    "bookmarkEnd",
    "proofErr",
    "permStart",
    "permEnd",
    "commentRangeStart",
    "commentRangeEnd",
    "moveFromRangeStart",
    "moveFromRangeEnd",
    "moveToRangeStart",
    "moveToRangeEnd",
    "customXmlInsRangeStart",
    "customXmlInsRangeEnd",
    "customXmlDelRangeStart",
    "customXmlDelRangeEnd",
    "sdtPr",
    "sdtEndPr",
    "smartTagPr",
    "customXmlPr",
];

fn walk(e: &Elem, st: &mut Stream, path: &mut Vec<usize>) {
    for (i, c) in e.children.iter().enumerate() {
        let Node::Elem(c) = c else { continue };
        path.push(i);
        match local(c, st.w) {
            Some(b"r") => run(c, st, path),
            Some(l) if TRANSPARENT.iter().any(|n| n.as_bytes() == l) => walk(c, st, path),
            Some(l) if INVISIBLE.iter().any(|n| n.as_bytes() == l) => {}
            Some(l) if MARKERS.iter().any(|n| n.as_bytes() == l) => {}
            // Hyperlinks, simple fields, math, anything unknown.
            _ => st.barrier(),
        }
        path.pop();
    }
}

fn run(r: &Elem, st: &mut Stream, path: &[usize]) {
    let code = run_is_code(r, st.w);
    for (i, c) in r.children.iter().enumerate() {
        let Node::Elem(c) = c else { continue };
        match local(c, st.w) {
            Some(b"rPr") => {}
            Some(b"fldChar") => {
                match c.attr(&name(st.w, "fldCharType")) {
                    Some(b"begin") => st.fields += 1,
                    Some(b"end") => st.fields = st.fields.saturating_sub(1),
                    _ => {}
                }
                st.barrier();
            }
            Some(b"t") if !code && st.fields == 0 => {
                let text: String = c
                    .children
                    .iter()
                    .filter_map(|n| match n {
                        Node::Text(t) => Some(unescape(t)),
                        _ => None,
                    })
                    .collect();
                let start = st.chars.len();
                st.chars.extend(text.chars());
                let len = st.chars.len() - start;
                st.editable.extend(std::iter::repeat(true).take(len));
                if len > 0 {
                    let mut p = path.to_vec();
                    p.push(i);
                    st.segs.push(Seg {
                        path: p,
                        start,
                        len,
                    });
                }
            }
            _ => st.barrier(),
        }
    }
}

fn process_paragraph(
    p: &mut Elem,
    w: &[u8],
    opts: &TypographyOptions,
    report: &mut TypographyReport,
) {
    if paragraph_is_code(p, w) {
        return;
    }
    let mut st = Stream {
        w,
        chars: Vec::new(),
        editable: Vec::new(),
        segs: Vec::new(),
        fields: 0,
    };
    walk(p, &mut st, &mut Vec::new());
    if st.segs.is_empty() {
        return;
    }
    let before = report.total();
    let edits = compute_edits(&st.chars, &st.editable, opts, report);
    if report.total() == before {
        return;
    }
    report.paragraphs_changed += 1;
    for seg in &st.segs {
        let range = seg.start..seg.start + seg.len;
        if edits[range.clone()].iter().all(Option::is_none) {
            continue;
        }
        let mut text = String::new();
        for i in range {
            match &edits[i] {
                Some(s) => text.push_str(s),
                None => text.push(st.chars[i]),
            }
        }
        let t = elem_at(p, &seg.path);
        t.children = vec![Node::Text(escape(&text).into_bytes())];
        if (text.starts_with(' ') || text.ends_with(' ')) && t.attr(b"xml:space").is_none() {
            t.attrs.push((b"xml:space".to_vec(), b"preserve".to_vec()));
        }
    }
}

fn elem_at<'a>(mut e: &'a mut Elem, path: &[usize]) -> &'a mut Elem {
    for &i in path {
        e = match &mut e.children[i] {
            Node::Elem(c) => c,
            _ => unreachable!("segment path points at an element"),
        };
    }
    e
}

// ---------------------------------------------------------------------------
// rules

/// Multi-part abbreviations; the first letter also matches upper case
/// (sentence start: `Z. B.`).
const ABBREVIATIONS: &[&[&str]] = &[
    &["z", "B"],
    &["d", "h"],
    &["u", "a"],
    &["o", "Ä"],
    &["o", "ä"],
    &["u", "Ä"],
    &["u", "ä"],
    &["u", "U"],
    &["v", "a"],
    &["i", "d", "R"],
    &["s", "o"],
    &["s", "u"],
    &["z", "T"],
    &["z", "Z"],
    &["z", "Zt"],
    &["m", "E"],
    &["u", "E"],
    &["m", "W"],
    &["m", "a", "W"],
    &["o", "g"],
    &["u", "v", "m"],
    &["u", "zw"],
    &["u", "dgl"],
    &["n", "Chr"],
    &["v", "Chr"],
    &["a", "a", "O"],
    &["i", "e", "S"],
    &["i", "w", "S"],
    &["z", "Hd"],
    &["d", "i"],
];

/// Abbreviations that precede a number: `S. 12`.
const NUMBER_ABBREVIATIONS: &[&str] = &[
    "S", "Nr", "Nrn", "Abs", "Art", "Bd", "Bde", "Kap", "Abb", "Tab", "Fn", "Anm", "Ziff", "Rn",
    "Rdnr", "Sp", "Jg", "Vol", "No", "Bl", "Lfg", "Abschn", "Tz",
];

/// Units after a number: `10 km`. Matched exactly, followed by a non
/// alphanumeric character.
const UNITS: &[&str] = &[
    "%", "‰", "°C", "°F", "°", "km²", "km/h", "km", "m²", "m³", "m", "cm²", "cm", "mm", "µm", "nm",
    "kg", "g", "mg", "t", "l", "ml", "cl", "dl", "hl", "h", "min", "s", "ms", "Hz", "kHz", "MHz",
    "GHz", "W", "kW", "MW", "GW", "kWh", "MWh", "V", "kV", "mA", "Pa", "hPa", "bar", "ha", "€",
    "$", "£", "EUR", "USD", "CHF", "Mio.", "Mrd.", "Tsd.", "Bit", "Byte", "KB", "MB", "GB", "TB",
    "kB", "dB", "kJ", "kcal", "Std.", "Min.", "Sek.",
];

/// Words that make a following `NNN-NNNN` an identifier, not a range.
const ID_CONTEXT: &[&str] = &[
    "isbn",
    "issn",
    "tel",
    "telefon",
    "fax",
    "mobil",
    "handy",
    "plz",
    "hrb",
    "hra",
    "az",
    "aktenzeichen",
    "kto",
    "konto",
    "blz",
    "iban",
    "bic",
    "ust-idnr",
    "steuernr",
    "kundennr",
    "rechnungsnr",
];

fn is_boundary(c: Option<&char>) -> bool {
    match c {
        None => true,
        Some(c) => c.is_whitespace() || *c == BARRIER,
    }
}

fn is_space_like(c: char) -> bool {
    c == ' ' || c == NBSP || c == NNBSP
}

struct Ctx<'a> {
    chars: &'a [char],
    editable: &'a [bool],
    protected: Vec<bool>,
    edits: Vec<Option<String>>,
}

impl Ctx<'_> {
    fn can_edit(&self, i: usize) -> bool {
        i < self.chars.len() && self.editable[i] && !self.protected[i] && self.edits[i].is_none()
    }
    fn at(&self, i: usize) -> Option<char> {
        self.chars.get(i).copied()
    }
    /// Replace the plain space at `i`; true when something changed.
    fn space_to(&mut self, i: usize, to: char) -> bool {
        if self.at(i) == Some(' ') && self.can_edit(i) {
            self.edits[i] = Some(to.to_string());
            true
        } else {
            false
        }
    }
    /// Chars starting at `i` equal `s`.
    fn starts(&self, i: usize, s: &str) -> bool {
        (i..).zip(s.chars()).all(|(j, c)| self.at(j) == Some(c))
    }
}

/// Mark tokens that look like URLs, e-mail addresses or paths.
fn protect_tokens(chars: &[char]) -> Vec<bool> {
    let mut protected = vec![false; chars.len()];
    let mut i = 0;
    while i < chars.len() {
        if is_boundary(chars.get(i)) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && !is_boundary(chars.get(i)) {
            i += 1;
        }
        let token: String = chars[start..i].iter().collect();
        let lower = token.to_lowercase();
        if lower.contains("://")
            || lower.starts_with("www.")
            || lower.contains('@')
            || lower.contains('\\')
            || (lower.contains('/') && lower.contains('.'))
        {
            protected[start..i].iter_mut().for_each(|p| *p = true);
        }
    }
    protected
}

fn compute_edits(
    chars: &[char],
    editable: &[bool],
    opts: &TypographyOptions,
    report: &mut TypographyReport,
) -> Vec<Option<String>> {
    let mut cx = Ctx {
        chars,
        editable,
        protected: protect_tokens(chars),
        edits: vec![None; chars.len()],
    };
    if opts.ellipsis {
        report.ellipses += rule_ellipsis(&mut cx);
    }
    if opts.spaced_dashes {
        report.spaced_dashes += rule_spaced_dashes(&mut cx);
    }
    if opts.ranges {
        report.ranges += rule_ranges(&mut cx);
    }
    if opts.abbreviations {
        let space = if opts.narrow_abbreviation_space {
            NNBSP
        } else {
            NBSP
        };
        report.abbreviations += rule_abbreviations(&mut cx, space);
    }
    if opts.abbrev_numbers {
        report.abbrev_numbers += rule_abbrev_numbers(&mut cx);
    }
    if opts.units {
        report.units += rule_units(&mut cx);
    }
    if opts.percent_space {
        report.percent_space += rule_percent_space(&mut cx);
    }
    cx.edits
}

fn rule_ellipsis(cx: &mut Ctx) -> usize {
    let mut n = 0;
    let mut i = 0;
    while i + 3 <= cx.chars.len() {
        let three = cx.starts(i, "...");
        let isolated = (i == 0 || cx.at(i - 1) != Some('.')) && cx.at(i + 3) != Some('.');
        if three && isolated && (i..i + 3).all(|j| cx.can_edit(j)) {
            cx.edits[i] = Some(ELLIPSIS.into());
            cx.edits[i + 1] = Some(String::new());
            cx.edits[i + 2] = Some(String::new());
            n += 1;
            i += 3;
        } else {
            i += 1;
        }
    }
    n
}

fn rule_spaced_dashes(cx: &mut Ctx) -> usize {
    let mut n = 0;
    let mut i = 1;
    while i + 1 < cx.chars.len() {
        if cx.at(i) == Some('-') && cx.at(i - 1).is_some_and(is_space_like) {
            let double = cx.at(i + 1) == Some('-');
            let after = if double { i + 2 } else { i + 1 };
            let ok = cx.at(after).is_some_and(is_space_like)
                && cx.can_edit(i)
                && (!double || cx.can_edit(i + 1));
            if ok {
                cx.edits[i] = Some(EN_DASH.into());
                if double {
                    cx.edits[i + 1] = Some(String::new());
                }
                n += 1;
                i = after;
                continue;
            }
        }
        i += 1;
    }
    n
}

fn rule_ranges(cx: &mut Ctx) -> usize {
    let mut n = 0;
    let len = cx.chars.len();
    let mut i = 0;
    let mut prev_token = String::new();
    while i < len {
        if is_boundary(cx.chars.get(i)) {
            i += 1;
            continue;
        }
        let start = i;
        while i < len && !is_boundary(cx.chars.get(i)) {
            i += 1;
        }
        let end = i;
        // Strip enclosing punctuation.
        let mut a = start;
        while a < end && matches!(cx.chars[a], '(' | '[') {
            a += 1;
        }
        let mut b = end;
        while b > a
            && matches!(
                cx.chars[b - 1],
                ')' | ']' | ',' | '.' | ';' | ':' | '!' | '?'
            )
        {
            b -= 1;
        }
        let core: String = cx.chars[a..b].iter().collect();
        let token: String = cx.chars[start..end].iter().collect();
        if let Some(hyphen) = range_hyphen(&core, &prev_token) {
            let pos = a + hyphen;
            if cx.can_edit(pos) {
                cx.edits[pos] = Some(EN_DASH.into());
                n += 1;
            }
        }
        prev_token = token;
    }
    n
}

/// Char offset of the hyphen when `core` is a numeric range `D-D`.
fn range_hyphen(core: &str, prev_token: &str) -> Option<usize> {
    let (left, right) = core.split_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.len() <= 4 && s.chars().all(|c| c.is_ascii_digit());
    if !digits(left) || !digits(right) {
        return None;
    }
    if left.len() > 1 && left.starts_with('0') {
        return None; // phone prefixes, ISSN parts
    }
    let prev = prev_token.trim_end_matches([':', '.', ',']).to_lowercase();
    if ID_CONTEXT.contains(&prev.as_str()) {
        return None;
    }
    let (l, r): (u32, u32) = (left.parse().ok()?, right.parse().ok()?);
    // `1990-95`, `112-14`: abbreviated upper bound. Otherwise ascending.
    if right.len() >= left.len() && r <= l {
        return None;
    }
    Some(left.chars().count())
}

fn rule_abbreviations(cx: &mut Ctx, space: char) -> usize {
    let mut n = 0;
    for i in 0..cx.chars.len() {
        if i > 0 && !is_boundary(cx.chars.get(i - 1)) && !matches!(cx.chars[i - 1], '(' | '[') {
            continue;
        }
        for parts in ABBREVIATIONS {
            if let Some(spaces) = match_abbreviation(cx, i, parts) {
                let mut changed = false;
                for s in spaces {
                    changed |= cx.space_to(s, space);
                }
                if changed {
                    n += 1;
                }
                break;
            }
        }
    }
    n
}

/// Positions of the separating spaces when `parts` matches at `i`.
fn match_abbreviation(cx: &Ctx, i: usize, parts: &[&str]) -> Option<Vec<usize>> {
    let mut j = i;
    let mut spaces = Vec::new();
    for (k, part) in parts.iter().enumerate() {
        for (m, pc) in part.chars().enumerate() {
            let c = cx.at(j)?;
            let ok = if k == 0 && m == 0 {
                c.to_lowercase().eq(pc.to_lowercase())
            } else {
                c == pc
            };
            if !ok {
                return None;
            }
            j += 1;
        }
        if cx.at(j) != Some('.') {
            return None;
        }
        j += 1;
        if k + 1 < parts.len() {
            if !cx.at(j).is_some_and(is_space_like) {
                return None;
            }
            spaces.push(j);
            j += 1;
        }
    }
    // `z. B.` must not run on into a word (`z. B.x`).
    if cx.at(j).is_some_and(char::is_alphanumeric) {
        return None;
    }
    Some(spaces)
}

fn rule_abbrev_numbers(cx: &mut Ctx) -> usize {
    let mut n = 0;
    let len = cx.chars.len();
    for i in 0..len {
        let at_boundary =
            i == 0 || is_boundary(cx.chars.get(i - 1)) || matches!(cx.chars[i - 1], '(' | '[');
        // `§ 3`, `§§ 3`
        if cx.at(i) == Some('§') && (i == 0 || cx.at(i - 1) != Some('§')) {
            let sp = if cx.at(i + 1) == Some('§') {
                i + 2
            } else {
                i + 1
            };
            if cx.at(sp + 1).is_some_and(|c| c.is_ascii_digit()) && cx.space_to(sp, NBSP) {
                n += 1;
            }
            continue;
        }
        if !at_boundary {
            continue;
        }
        for abbr in NUMBER_ABBREVIATIONS {
            let dot = i + abbr.chars().count();
            if cx.starts(i, abbr) && cx.at(dot) == Some('.') {
                if cx.at(dot + 2).is_some_and(|c| c.is_ascii_digit()) && cx.space_to(dot + 1, NBSP)
                {
                    n += 1;
                }
                break;
            }
        }
    }
    n
}

fn rule_units(cx: &mut Ctx) -> usize {
    let mut n = 0;
    for i in 1..cx.chars.len() {
        if cx.at(i) != Some(' ') || !cx.at(i - 1).is_some_and(|c| c.is_ascii_digit()) {
            continue;
        }
        for unit in UNITS {
            if cx.starts(i + 1, unit) {
                let after = i + 1 + unit.chars().count();
                if !cx.at(after).is_some_and(char::is_alphanumeric) && cx.space_to(i, NBSP) {
                    n += 1;
                    break;
                }
            }
        }
    }
    n
}

fn rule_percent_space(cx: &mut Ctx) -> usize {
    let mut n = 0;
    for i in 0..cx.chars.len() {
        let is_digit = cx.at(i).is_some_and(|c| c.is_ascii_digit());
        let pct = matches!(cx.at(i + 1), Some('%') | Some('‰'));
        if is_digit
            && pct
            && !cx.at(i + 2).is_some_and(char::is_alphanumeric)
            && cx.can_edit(i)
            && cx.can_edit(i + 1)
        {
            cx.edits[i] = Some(format!("{}{NBSP}", cx.chars[i]));
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ns::{PART_DOCUMENT, PART_FOOTNOTES};

    fn de(s: &str) -> String {
        typeset_text(s, &TypographyOptions::default()).0
    }

    fn only(f: impl Fn(&mut TypographyOptions)) -> TypographyOptions {
        let mut o = TypographyOptions {
            abbreviations: false,
            abbrev_numbers: false,
            units: false,
            percent_space: false,
            ranges: false,
            spaced_dashes: false,
            ellipsis: false,
            narrow_abbreviation_space: true,
        };
        f(&mut o);
        o
    }

    // --- abbreviations ----------------------------------------------------

    #[test]
    fn abbreviations_get_narrow_nbsp() {
        let (out, r) = typeset_text(
            "Das ist z. B. gut, d. h. sehr.",
            &TypographyOptions::default(),
        );
        assert_eq!(out, "Das ist z.\u{202F}B. gut, d.\u{202F}h. sehr.");
        assert_eq!(r.abbreviations, 2);
    }

    #[test]
    fn abbreviation_at_sentence_start_and_three_parts() {
        assert_eq!(de("Z. B. hier"), "Z.\u{202F}B. hier");
        assert_eq!(de("i. d. R. so"), "i.\u{202F}d.\u{202F}R. so");
        assert_eq!(de("(u. a. hier)"), "(u.\u{202F}a. hier)");
    }

    #[test]
    fn abbreviation_space_can_be_full_nbsp() {
        let o = TypographyOptions {
            narrow_abbreviation_space: false,
            ..Default::default()
        };
        assert_eq!(typeset_text("z. B.", &o).0, "z.\u{00A0}B.");
    }

    #[test]
    fn abbreviation_not_inside_words() {
        // "Bau. a." — the `u` belongs to a word.
        assert_eq!(de("Bau. a. b"), "Bau. a. b");
        // Unspaced forms are left alone (no insertion).
        assert_eq!(de("z.B. hier"), "z.B. hier");
        // Second part must match case exactly.
        assert_eq!(de("Haus u. Auto"), "Haus u. Auto");
    }

    #[test]
    fn existing_nbsp_is_not_touched_or_counted() {
        let (out, r) = typeset_text(
            "z.\u{00A0}B. und S.\u{00A0}12",
            &TypographyOptions::default(),
        );
        assert_eq!(out, "z.\u{00A0}B. und S.\u{00A0}12");
        assert_eq!(r.total(), 0);
    }

    // --- abbreviation + number --------------------------------------------

    #[test]
    fn abbreviation_numbers_get_nbsp() {
        let (out, r) = typeset_text(
            "Siehe S. 12, Nr. 5, Abs. 2 und § 3 sowie §§ 4, Sp. 7, Abschn. 3",
            &only(|o| o.abbrev_numbers = true),
        );
        assert_eq!(
            out,
            "Siehe S.\u{A0}12, Nr.\u{A0}5, Abs.\u{A0}2 und §\u{A0}3 sowie §§\u{A0}4, Sp.\u{A0}7, Abschn.\u{A0}3"
        );
        assert_eq!(r.abbrev_numbers, 7);
    }

    #[test]
    fn abbreviation_numbers_need_a_digit_and_a_boundary() {
        let o = only(|o| o.abbrev_numbers = true);
        assert_eq!(typeset_text("Kurs. 12", &o).0, "Kurs. 12");
        assert_eq!(typeset_text("S. viele", &o).0, "S. viele");
    }

    // --- units ------------------------------------------------------------

    #[test]
    fn number_and_unit_get_nbsp() {
        let (out, r) = typeset_text(
            "10 km, 5 %, 20 °C, 3 Mio. Euro, 2,5 kg, 100 m² und 7 €",
            &only(|o| o.units = true),
        );
        assert_eq!(
            out,
            "10\u{A0}km, 5\u{A0}%, 20\u{A0}°C, 3\u{A0}Mio. Euro, 2,5\u{A0}kg, 100\u{A0}m² und 7\u{A0}€"
        );
        assert_eq!(r.units, 7);
    }

    #[test]
    fn units_only_as_whole_words() {
        let o = only(|o| o.units = true);
        assert_eq!(typeset_text("10 mal", &o).0, "10 mal");
        assert_eq!(typeset_text("in 3 Tagen", &o).0, "in 3 Tagen");
        assert_eq!(typeset_text("Gruppe 5 hat", &o).0, "Gruppe 5 hat");
    }

    #[test]
    fn percent_space_insertion_is_opt_in() {
        assert_eq!(de("5% mehr"), "5% mehr");
        let o = only(|o| o.percent_space = true);
        let (out, r) = typeset_text("5% mehr, 100%ig", &o);
        assert_eq!(out, "5\u{A0}% mehr, 100%ig");
        assert_eq!(r.percent_space, 1);
    }

    // --- ranges -----------------------------------------------------------

    #[test]
    fn numeric_ranges_get_en_dash() {
        let (out, r) = typeset_text(
            "1990-1995, S. 12-14, (1990-95) und 3-4.",
            &only(|o| o.ranges = true),
        );
        assert_eq!(out, "1990–1995, S. 12–14, (1990–95) und 3–4.");
        assert_eq!(r.ranges, 4);
    }

    #[test]
    fn compounds_isbns_dates_and_phones_keep_their_hyphen() {
        let o = only(|o| o.ranges = true);
        for s in [
            "3-mal",
            "5-fach",
            "3-4-Zimmer-Wohnung",
            "10-15-jährig",
            "ISBN 978-3-16-148410-0",
            "ISBN: 3-16",
            "ISSN 1234-5679",
            "Tel. 0711-1234",
            "Tel. 711-1234",
            "2024-01-15",
            "0711-123456",
            "Ergebnis 3-2",
            "A4-Format",
            "Covid-19",
            "https://example.org/1990-1995",
        ] {
            assert_eq!(typeset_text(s, &o).0, s, "{s}");
        }
    }

    // --- dashes and ellipsis ----------------------------------------------

    #[test]
    fn spaced_hyphen_becomes_en_dash() {
        let (out, r) = typeset_text(
            "Wort - Wort und Satz -- Satz",
            &only(|o| o.spaced_dashes = true),
        );
        assert_eq!(out, "Wort – Wort und Satz – Satz");
        assert_eq!(r.spaced_dashes, 2);
    }

    #[test]
    fn unspaced_or_leading_hyphens_stay() {
        let o = only(|o| o.spaced_dashes = true);
        for s in [
            "Bindestrich-Wort",
            "- Aufzählung",
            "Wort -",
            "Ost- und Westteil",
        ] {
            assert_eq!(typeset_text(s, &o).0, s, "{s}");
        }
    }

    #[test]
    fn three_dots_become_an_ellipsis() {
        let (out, r) = typeset_text("Und dann... [...] Ende", &only(|o| o.ellipsis = true));
        assert_eq!(out, "Und dann… […] Ende");
        assert_eq!(r.ellipses, 2);
    }

    #[test]
    fn ellipsis_leaves_other_dot_runs_and_urls() {
        let o = only(|o| o.ellipsis = true);
        for s in [
            "Punkte ....",
            "a..b",
            "siehe https://x.org/a...b",
            "x/y/.../z.txt",
        ] {
            assert_eq!(typeset_text(s, &o).0, s, "{s}");
        }
    }

    #[test]
    fn already_correct_text_is_untouched() {
        let s = "z.\u{202F}B. S.\u{A0}12–14, 1990–1995 – so… 5\u{A0}%";
        let (out, r) = typeset_text(s, &TypographyOptions::default());
        assert_eq!(out, s);
        assert_eq!(r.total(), 0);
    }

    #[test]
    fn email_and_url_tokens_are_protected() {
        let s = "Mail an max@example.org... oder www.example.org/1990-1995";
        let (out, _) = typeset_text(s, &TypographyOptions::default());
        assert_eq!(out, s);
    }

    // --- package level ----------------------------------------------------

    fn pkg(body: &str) -> Package {
        let mut p = Package::new();
        p.set_part("[Content_Types].xml", b"<Types/>".to_vec());
        p.set_part(
            PART_DOCUMENT,
            format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#).into_bytes(),
        );
        p
    }

    fn doc(p: &Package) -> String {
        String::from_utf8(p.get_part(PART_DOCUMENT).unwrap().to_vec()).unwrap()
    }

    #[test]
    fn pattern_split_across_runs_keeps_run_formatting() {
        // "z." is italic, " B." plain, "1990-" bold, "1995" plain.
        let mut p = pkg(
            r#"<w:p><w:r><w:rPr><w:i/></w:rPr><w:t>z.</w:t></w:r><w:r><w:t xml:space="preserve"> B. 1990</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>-</w:t></w:r><w:r><w:t>1995..</w:t></w:r><w:r><w:t>.</w:t></w:r></w:p>"#,
        );
        let r = typography_in_package(&mut p, &TypographyOptions::default()).unwrap();
        assert_eq!(r.abbreviations, 1);
        assert_eq!(r.ranges, 1);
        assert_eq!(r.ellipses, 1);
        assert_eq!(r.paragraphs_changed, 1);
        let d = doc(&p);
        assert!(d.contains("<w:rPr><w:i/></w:rPr><w:t>z.</w:t>"), "{d}");
        assert!(
            d.contains("<w:t xml:space=\"preserve\">\u{202F}B. 1990</w:t>"),
            "{d}"
        );
        assert!(
            d.contains("<w:rPr><w:b/></w:rPr><w:t>\u{2013}</w:t>"),
            "{d}"
        );
        assert!(d.contains("<w:t>1995\u{2026}</w:t>"), "{d}");
        assert!(d.contains("<w:r><w:t></w:t></w:r>"), "{d}");
    }

    #[test]
    fn fields_hyperlinks_and_code_are_untouched() {
        let body = r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGEREF a - b </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>S. 1990-1995</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p><w:p><w:hyperlink r:id="rId5" xmlns:r="urn:r"><w:r><w:t>z. B. 1990-1995</w:t></w:r></w:hyperlink></w:p><w:p><w:pPr><w:pStyle w:val="SourceCode"/></w:pPr><w:r><w:t>x = a - b...</w:t></w:r></w:p><w:p><w:r><w:rPr><w:rStyle w:val="VerbatimChar"/></w:rPr><w:t>1990-1995...</w:t></w:r><w:r><w:rPr><w:rFonts w:ascii="Courier New" w:hAnsi="Courier New"/></w:rPr><w:t>a - b</w:t></w:r></w:p>"#;
        let mut p = pkg(body);
        let before = doc(&p);
        let r = typography_in_package(&mut p, &TypographyOptions::default()).unwrap();
        assert_eq!(r.total(), 0);
        assert!(r.parts.is_empty());
        assert_eq!(doc(&p), before, "untouched part stays byte-identical");
    }

    #[test]
    fn tabs_and_note_references_are_boundaries() {
        // `S.<tab>12` is not `S. 12`; a footnote reference between "z." and
        // " B." breaks the abbreviation.
        let mut p = pkg(
            r#"<w:p><w:r><w:t>S.</w:t><w:tab/><w:t>12 z.</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r><w:r><w:t xml:space="preserve"> B. ok</w:t></w:r></w:p>"#,
        );
        let r = typography_in_package(&mut p, &TypographyOptions::default()).unwrap();
        assert_eq!(r.total(), 0, "{r:?}");
    }

    #[test]
    fn footnotes_part_is_processed() {
        let mut p = pkg(r#"<w:p><w:r><w:t>Text</w:t></w:r></w:p>"#);
        p.set_part(
            PART_FOOTNOTES,
            br#"<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:footnote w:id="1"><w:p><w:r><w:t>Vgl. ebd., S. 12-14.</w:t></w:r></w:p></w:footnote></w:footnotes>"#.to_vec(),
        );
        let r = typography_in_package(&mut p, &TypographyOptions::default()).unwrap();
        assert_eq!(r.parts, vec![PART_FOOTNOTES.to_string()]);
        let f = String::from_utf8(p.get_part(PART_FOOTNOTES).unwrap().to_vec()).unwrap();
        assert!(f.contains("S.\u{A0}12\u{2013}14."), "{f}");
    }
}
