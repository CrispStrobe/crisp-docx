//! Paragraphs whose translation probably lacks a sentence.
//!
//! Measured on human translations from English, Romanian, Chinese and Japanese, joined to
//! 1200 paragraphs of up to seven sentences: this finds 65 to 73 % of those with one
//! sentence taken out, 82 to 89 % of those with up to four sentences, and names 0.2 to
//! 0.7 % of the complete ones.

use crisp_docx_llm::sentences;

/// Complete translations are seldom shorter than this, compared with the others in the
/// document, if they have fewer sentences as well.
const SHORT: f64 = 0.85;

/// The length of shorter paragraphs says little.
const LONG: usize = 50;

/// Which of the texts and translations are clearly shorter than the others in the
/// document and have fewer sentences than their source.
pub fn omissions(pairs: &[(&str, &str)]) -> Vec<usize> {
    let ratio = |(text, translation): (&str, &str)| {
        translation.trim().chars().count() as f64 / text.trim().chars().count().max(1) as f64
    };
    let long = pairs.iter().filter(|(text, _)| width(text) >= LONG);
    let mut ratios: Vec<f64> = long.map(|&pair| ratio(pair)).collect();
    if ratios.len() < 3 {
        return Vec::new();
    }
    ratios.sort_by(f64::total_cmp);
    let usual = ratios[ratios.len() / 2];

    let several = |i: &usize| sentences(pairs[*i].0).len() > 1;
    let fewer = |i: &usize| sentences(pairs[*i].1).len() < sentences(pairs[*i].0).len();
    let several: Vec<usize> = (0..pairs.len()).filter(several).collect();
    let fewer: Vec<usize> = several.iter().copied().filter(fewer).collect();
    // Thai, for example, has no marks at the end of a sentence.
    if several.len() > 3 && 2 * fewer.len() > several.len() {
        return Vec::new();
    }
    let short = |i: &usize| ratio(pairs[*i]) < SHORT * usual;
    fewer.into_iter().filter(short).collect()
}

/// The number of characters, where a Chinese or Japanese one counts for more.
fn width(text: &str) -> usize {
    let width = |c: char| if c >= '\u{2e80}' { 5 } else { 2 };
    text.chars().map(width).sum::<usize>() / 2
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMPLETE: [(&str, &str); 3] = [
        (
            "The council met on Tuesday evening. It approved the new budget by a narrow margin.",
            "Der Rat tagte am Dienstagabend. Er nahm den neuen Haushalt mit knapper Mehrheit an.",
        ),
        (
            "Two members were absent because of illness, and nobody spoke for them.",
            "Zwei Mitglieder fehlten wegen Krankheit, und niemand sprach für sie.",
        ),
        (
            "Photographs are not allowed! Would you like to see it? Please write to the director.",
            "Fotos sind nicht erlaubt! Möchten Sie es sehen? Bitte schreiben Sie dem Direktor.",
        ),
    ];

    #[test]
    fn a_missing_sentence_is_found() {
        assert!(omissions(&COMPLETE).is_empty());
        let mut pairs = COMPLETE.to_vec();
        pairs[2].1 = "Fotos sind nicht erlaubt! Möchten Sie es sehen?";
        assert_eq!(omissions(&pairs), [2]);
        // Two sentences in one are no omission.
        pairs[2].1 = "Fotos sind nicht erlaubt, und wenn Sie es sehen möchten, schreiben Sie dem \
                      Direktor.";
        assert!(omissions(&pairs).is_empty());
        // Nothing to compare with.
        pairs[2].1 = "Fotos sind nicht erlaubt!";
        assert!(omissions(&pairs[1..]).is_empty());
        assert!(omissions(&[]).is_empty());
    }

    #[test]
    fn languages_without_marks_have_no_omissions() {
        let text = "It rained. We went home. Nobody complained about it at all, as far as I know.";
        let long = "ฝนตก เรากลับบ้าน ไม่มีใครบ่นเรื่องนี้เลยเท่าที่ฉันรู้ ทุกคนก็พอใจกับวันนั้นมาก";
        let mut pairs = vec![(text, long); 4];
        pairs.push((text, "ฝนตก เรากลับบ้าน"));
        assert!(omissions(&pairs).is_empty());
    }
}
