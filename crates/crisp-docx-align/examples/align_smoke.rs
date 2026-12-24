//! Live smoke test: align English / German sentences and carry a bold span over.
//!
//! Run:
//!   cargo run -p crisp-docx-align --features crispembed \
//!     --example align_smoke -- <gguf-path>

use crisp_docx_align::{align_texts, transfer_format_via_words, SourceRun, WordAlignOptions};
use crispembed::CrispEmbed;

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: align_smoke <multilingual-encoder.gguf>");
    let mut model = CrispEmbed::new(&path, 4).expect("load model");

    // Source text before, inside and after the bold span; translation.
    let cases = [
        (["The ", "dog", " is sleeping."], "Der Hund schläft."),
        (
            [
                "The classical tradition's ",
                "final word",
                " on religious matters",
            ],
            "Das letzte Wort der klassischen Tradition zu religiösen Fragen",
        ),
    ];
    for ([before, bold, after], tgt) in cases {
        let src = format!("{before}{bold}{after}");
        let a = align_texts(&mut model, &src, tgt, &WordAlignOptions::default()).expect("align");
        println!("\nEN: {src}\nDE: {tgt}");
        for &(s, t) in &a.word_edges {
            println!(
                "  {s:>2}: {:<12} ↔ {t:>2}: {}",
                a.src_words[s], a.tgt_words[t]
            );
        }
        let run = |text: &str, bold| SourceRun {
            text: text.to_string(),
            format_id: bold,
        };
        let runs = [run(before, false), run(bold, true), run(after, false)];
        for r in transfer_format_via_words(&runs, tgt, &a.word_edges, None) {
            println!(
                "  {} {:?}",
                if r.format_id { "bold " } else { "plain" },
                r.text
            );
        }
    }
}
