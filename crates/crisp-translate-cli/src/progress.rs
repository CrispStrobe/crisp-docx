//! Finished translations, saved while a run goes on, so that a run that was
//! interrupted or left something untranslated can be continued.
//!
//! The file lies next to the output, `out.docx.progress.jsonl`: one line with
//! the languages, then one line for each text with the terms of the glossary that
//! were used for it. It is deleted when all is done.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use crisp_docx_llm::Glossary;
use serde_json::{json, Value};

pub struct Progress {
    path: PathBuf,
    file: File,
    done: HashMap<String, String>,
    glossary: Glossary,
}

impl Progress {
    /// Open the progress file of `output`, or create it. This also shows, before
    /// any request is paid for, that the folder can be written to. Translations
    /// that were made with other terms than those of `glossary` do not count.
    pub fn open(
        output: &Path,
        source_lang: &str,
        target_lang: &str,
        glossary: Glossary,
    ) -> Result<Self> {
        let mut path = output.as_os_str().to_owned();
        path.push(".progress.jsonl");
        let path = PathBuf::from(path);
        let languages = json!({"source_lang": source_lang, "target_lang": target_lang});

        let old = match std::fs::read(&path) {
            Ok(old) => old,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let mut lines = old.split(|&b| b == b'\n');
        let first: Option<Value> = lines.next().and_then(|l| serde_json::from_slice(l).ok());
        let is_ours = first.as_ref().is_some_and(|f| f["target_lang"].is_string());
        if !old.is_empty() && !is_ours {
            anyhow::bail!("{} is not a progress file, please move it", path.display());
        }
        let done = if first.as_ref() == Some(&languages) {
            // A line that was cut off by a crash is not valid and left out.
            let entries = lines.filter_map(|l| serde_json::from_slice::<Value>(l).ok());
            let entry = |e: Value| {
                let text = e["text"].as_str()?;
                // Without a glossary there is no "terms", as in older files.
                let is_valid = e.get("terms") == terms(&glossary, text).as_ref();
                is_valid.then_some((text.into(), e["to"].as_str()?.into()))
            };
            entries.filter_map(entry).collect()
        } else {
            HashMap::new()
        };

        let keep = !done.is_empty();
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .append(keep)
            .truncate(!keep)
            .open(&path)
            .with_context(|| format!("cannot write next to the output: {}", path.display()))?;
        // The empty line ends one that was cut off.
        let start = if keep {
            "\n".to_string()
        } else {
            format!("{languages}\n")
        };
        file.write_all(start.as_bytes())
            .with_context(|| format!("writing {}", path.display()))?;
        Ok(Progress {
            path,
            file,
            done,
            glossary,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn len(&self) -> usize {
        self.done.len()
    }

    pub fn get(&self, text: &str) -> Option<&str> {
        self.done.get(text).map(String::as_str)
    }

    pub fn add(&mut self, text: &str, translation: String) -> Result<()> {
        let mut entry = json!({"text": text, "to": translation});
        if let Some(terms) = terms(&self.glossary, text) {
            entry["terms"] = terms;
        }
        let line = format!("{entry}\n");
        self.done.insert(text.to_string(), translation);
        self.file
            .write_all(line.as_bytes())
            .with_context(|| format!("writing {}", self.path.display()))
    }

    /// Everything is translated and saved.
    pub fn finish(mut self) {
        self.done.clear();
    }
}

/// The terms in `text` with their translations, if there are any.
fn terms(glossary: &Glossary, text: &str) -> Option<Value> {
    let terms = glossary.terms_in(text);
    let pairs = terms.iter().map(|t| json!([t.source, t.target]));
    (!terms.is_empty()).then(|| pairs.collect())
}

impl Drop for Progress {
    fn drop(&mut self) {
        // Without a translation in it, the file is of no use.
        if self.done.is_empty() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(name: &str) -> PathBuf {
        let name = format!("crisp-translate-{}-{name}.docx", std::process::id());
        std::env::temp_dir().join(name)
    }

    #[test]
    fn continues_after_a_crash() {
        let out = output("crash");
        let mut p = Progress::open(&out, "English", "German", Glossary::default()).unwrap();
        p.add("one\n\"1\"", "eins".into()).unwrap();
        p.add("two", "zwei".into()).unwrap();
        let path = p.path().to_path_buf();
        drop(p);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.truncate(bytes.len() - 4);
        std::fs::write(&path, bytes).unwrap();

        let mut p = Progress::open(&out, "English", "German", Glossary::default()).unwrap();
        assert_eq!(
            (p.len(), p.get("one\n\"1\""), p.get("two")),
            (1, Some("eins"), None)
        );
        p.add("two", "zwei".into()).unwrap();
        drop(p);
        let p = Progress::open(&out, "English", "German", Glossary::default()).unwrap();
        assert_eq!((p.len(), p.get("two")), (2, Some("zwei")));
        p.finish();
        assert!(!path.exists());
    }

    #[test]
    fn other_terms_count_only_where_they_occur() {
        let out = output("terms");
        let open = |list: &str| {
            let glossary = Glossary::parse(list).unwrap();
            Progress::open(&out, "English", "German", glossary).unwrap()
        };
        let mut p = open("cat=Katze");
        p.add("a cat", "eine Katze".into()).unwrap();
        p.add("a dog", "ein Hund".into()).unwrap();
        drop(p);
        let mut p = open("cat=Kater");
        assert_eq!((p.get("a cat"), p.get("a dog")), (None, Some("ein Hund")));
        p.add("a cat", "ein Kater".into()).unwrap();
        drop(p);
        let p = open("cat=Kater\ndog=Rüde");
        assert_eq!((p.get("a cat"), p.get("a dog")), (Some("ein Kater"), None));
        drop(p);
        let p = open("");
        assert_eq!((p.get("a cat"), p.get("a dog")), (None, Some("ein Hund")));
        p.finish();
    }

    #[test]
    fn another_language_starts_over_and_other_files_are_left_alone() {
        let out = output("other");
        let mut p = Progress::open(&out, "English", "German", Glossary::default()).unwrap();
        p.add("one", "eins".into()).unwrap();
        let path = p.path().to_path_buf();
        drop(p);
        let p = Progress::open(&out, "English", "French", Glossary::default()).unwrap();
        assert_eq!(p.len(), 0);
        drop(p);
        assert!(!path.exists());

        std::fs::write(&path, "my notes").unwrap();
        assert!(Progress::open(&out, "English", "German", Glossary::default()).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"my notes");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_folder_that_does_not_exist_is_an_error() {
        let out = output("folder").join("out.docx");
        assert!(Progress::open(&out, "English", "German", Glossary::default()).is_err());
    }
}
