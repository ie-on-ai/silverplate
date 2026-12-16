//! The local record: one JSON line per check (hashes, ids and counts, never the text), and one
//! per personal row added or removed. It lives in the state folder, outside the dotfiles.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use silverplate_core::{skip_marker_count, Action, Audience, Finding, Format, Scope, TermList};

use crate::lists::Loaded;

const RECORD: &str = "record.jsonl";
/// Each stream's last check, so an unchanged check is found without reading the record.
const INDEX: &str = "index.json";
const LOCK: &str = "record.lock";

/// `$XDG_STATE_HOME/silverplate`, or `<home>/.local/state/silverplate`.
pub(crate) fn state_dir_from(xdg_state_home: Option<&str>, home: &Path) -> PathBuf {
    match xdg_state_home {
        Some(x) if !x.is_empty() => Path::new(x).join("silverplate"),
        _ => home.join(".local").join("state").join("silverplate"),
    }
}

/// Whether checks are recorded: not when `SILVERPLATE_RECORD` is `0`.
pub(crate) fn enabled() -> bool {
    std::env::var("SILVERPLATE_RECORD").as_deref() != Ok("0")
}

/// The entry point a check came through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Via {
    Cli,
    Mcp,
    Lsp,
}

/// One line of the record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Entry {
    Check(CheckEntry),
    PersonalAdd(PersonalAddEntry),
    PersonalRemove(PersonalRemoveEntry),
}

/// A check: what was checked, against which lists, and how many findings each row gave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CheckEntry {
    pub v: u32,
    pub time: String,
    pub via: Via,
    /// The key of the document (its path or the name the caller gave); `None` for unnamed text.
    pub doc: Option<String>,
    /// The hash of the text checked.
    pub content: String,
    /// The fingerprint of every row in effect, the reader and the chosen packs.
    pub lists: String,
    /// `lists` over the rows as they were before the personal rows went over them.
    pub main: String,
    pub reader: Option<String>,
    pub packs: Vec<String>,
    /// `ko` or `en`; `None` when the lists loaded for both.
    pub language: Option<String>,
    pub skip_markers: usize,
    pub findings: Vec<FindingCount>,
    /// The model that wrote the text, normalised; absent when not named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The length of the text checked, in Unicode scalar values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chars: Option<usize>,
}

/// How many findings of one kind one row gave in a check, repeats included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FindingCount {
    /// The pack, reader layer (`reader:<id>`), `personal`, `--terms` or `project` the row came
    /// from; `markup` for the code checks.
    pub pack: String,
    pub term: String,
    pub kind: String,
    pub count: usize,
}

/// A personal row added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PersonalAddEntry {
    pub v: u32,
    pub time: String,
    pub term: String,
    pub kind: String,
    /// The wording to use instead, for a replace row.
    #[serde(rename = "use")]
    pub use_words: Option<String>,
    pub scope: String,
    pub doc: Option<String>,
    /// The sentence the row answered, kept on this machine only.
    pub sentence: Option<String>,
}

/// A personal row removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PersonalRemoveEntry {
    pub v: u32,
    pub time: String,
    pub term: String,
    pub scope: String,
}

/// The key of a file: the hash of its canonical absolute path, or of the path as given when it
/// cannot be made canonical.
pub(crate) fn doc_key_for_path(path: &Path) -> String {
    let path = crate::lists::canonical(path).unwrap_or_else(|_| path.to_path_buf());
    short_hash(path.as_os_str().as_encoded_bytes())
}

/// The key of a document the caller named.
pub(crate) fn doc_key_for_name(name: &str) -> String {
    short_hash(name.as_bytes())
}

/// The first 16 hex digits of the SHA-256 of `bytes`.
fn short_hash(bytes: &[u8]) -> String {
    let mut hex = format!("{:x}", Sha256::digest(bytes));
    hex.truncate(16);
    hex
}

/// The build of silverplate (set by `build.rs`), in both fingerprints: an install that matches
/// differently is not taken for the same lists.
const BUILD_ID: &str = env!("SILVERPLATE_BUILD_ID");

/// The fingerprint of `rows` (each row's term, regex, gloss, action, audience and scope, in
/// order), of `loaded`'s reader and chosen packs, and of this build.
fn fingerprint(loaded: &Loaded, rows: &TermList) -> String {
    fingerprint_for(loaded, rows, BUILD_ID)
}

/// [`fingerprint`] with `build` as the build.
fn fingerprint_for(loaded: &Loaded, rows: &TermList, build: &str) -> String {
    let mut text = String::new();
    for row in rows.iter() {
        let action = match row.action {
            Action::Explain => "explain",
            Action::Replace => "replace",
            Action::Keep => "keep",
        };
        let scope = match row.scope {
            Scope::Prose => "prose",
            Scope::Raw => "raw",
        };
        let audience = row.audience.map_or("", Audience::as_str);
        let fields = [
            row.term.as_str(),
            &row.regex,
            &row.gloss,
            action,
            audience,
            scope,
        ];
        text.push_str(&fields.join("\u{1f}"));
        text.push('\u{1e}');
    }
    let reader = loaded.reader.as_ref().map_or("", |r| r.id.as_str());
    let register = loaded.register.as_deref().unwrap_or("");
    text.push_str(&[reader, &loaded.chosen_ids.join(","), register, build].join("\u{1f}"));
    short_hash(text.as_bytes())
}

/// The findings counted per (row origin, term, kind), repeats included. A jargon finding's
/// origin is the list its row came from; every other rule is a code check, `markup`.
fn finding_counts(loaded: &Loaded, findings: &[Finding]) -> Vec<FindingCount> {
    let mut counts: BTreeMap<(&str, &str, &str), usize> = BTreeMap::new();
    for f in findings {
        let pack = if f.rule == "jargon" {
            loaded.origin(&f.term).unwrap_or("unknown")
        } else {
            "markup"
        };
        *counts.entry((pack, &f.term, f.kind.as_str())).or_default() += 1;
    }
    counts
        .into_iter()
        .map(|((pack, term, kind), count)| FindingCount {
            pack: pack.to_string(),
            term: term.to_string(),
            kind: kind.to_string(),
            count,
        })
        .collect()
}

/// One check to record.
pub(crate) struct CheckInput<'a> {
    pub via: Via,
    pub doc: Option<String>,
    pub text: &'a str,
    pub format: Format,
    pub loaded: &'a Loaded,
    /// Every finding the check returned, repeats included.
    pub findings: &'a [Finding],
    /// The model that wrote the text, as the caller gave it; [`normalize_model`] cleans it.
    pub model: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recorded {
    Written,
    /// The document's stream already ends in a check of the same text against the same lists.
    Unchanged,
}

/// The last check of a stream, as the index keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Last {
    content: String,
    lists: String,
}

/// The stream a check belongs to: `doc|reader|packs`. Unnamed text has none.
pub(crate) fn stream_key(entry: &CheckEntry) -> Option<String> {
    let doc = entry.doc.as_deref()?;
    let reader = entry.reader.as_deref().unwrap_or("");
    Some(format!("{doc}|{reader}|{}", entry.packs.join(",")))
}

/// A model name trimmed, lowercased and cut to 64 characters; `None` when nothing is left.
/// Trimmed and lowercased; spaces become `-`; only ASCII letters, digits and `._:/@+-` are kept
/// (a report made from the record may be published); at most 64 characters.
pub(crate) fn normalize_model(raw: &str) -> Option<String> {
    let name: String = raw
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "._:/@+-".contains(*c))
        .take(64)
        .collect();
    (!name.is_empty()).then_some(name)
}

/// The model named by `arg`, else by `SILVERPLATE_MODEL`, normalised; `None` when neither names one.
pub(crate) fn model_from(arg: Option<&str>) -> Option<String> {
    arg.and_then(normalize_model)
        .or_else(|| std::env::var("SILVERPLATE_MODEL").ok().and_then(|raw| normalize_model(&raw)))
}

/// Records a check unless its stream's last check had the same text and lists.
pub(crate) fn record_check(state_dir: &Path, input: &CheckInput) -> Result<Recorded, String> {
    let mut entry = CheckEntry {
        v: 1,
        time: String::new(),
        via: input.via,
        doc: input.doc.clone(),
        content: short_hash(input.text.as_bytes()),
        lists: fingerprint(input.loaded, &input.loaded.terms),
        // The rows before the personal ones went over them, so a personal row that takes over
        // a pack row leaves `main` as it was.
        main: fingerprint(
            input.loaded,
            input
                .loaded
                .main_terms
                .as_ref()
                .unwrap_or(&input.loaded.terms),
        ),
        reader: input.loaded.reader.as_ref().map(|r| r.id.clone()),
        packs: input.loaded.chosen_ids.clone(),
        language: input.loaded.language.map(|l| l.code().to_string()),
        skip_markers: skip_marker_count(input.text, input.format),
        findings: finding_counts(input.loaded, input.findings),
        model: input.model.as_deref().and_then(normalize_model),
        chars: Some(input.text.chars().count()),
    };
    let last = Last {
        content: entry.content.clone(),
        lists: entry.lists.clone(),
    };
    let key = stream_key(&entry);
    let _lock = RecordLock::acquire(state_dir)?;
    // Timed under the lock, so the lines are in time order.
    entry.time = now();
    let Some(key) = key else {
        write_line(state_dir, &Entry::Check(entry))?;
        return Ok(Recorded::Written);
    };
    // A record deleted by hand leaves its index behind: start both again, or every unchanged
    // check would be dropped.
    let mut index = if state_dir.join(RECORD).exists() {
        read_index(state_dir)?
    } else {
        BTreeMap::new()
    };
    if index.get(&key) == Some(&last) {
        return Ok(Recorded::Unchanged);
    }
    write_line(state_dir, &Entry::Check(entry))?;
    index.insert(key, last);
    write_index(state_dir, &index)?;
    Ok(Recorded::Written)
}

/// Appends one entry. The commands go through [`record_row_change`].
#[cfg(test)]
pub(crate) fn append(state_dir: &Path, entry: &Entry) -> Result<(), String> {
    let _lock = RecordLock::acquire(state_dir)?;
    write_line(state_dir, entry)
}

/// Runs `change`, a write of personal rows, then appends `entry`, holding the record's lock
/// across both: a check that loads the changed rows waits, so its line comes after this one.
/// With `on` false (recording off) only `change` runs. A record that cannot be written never
/// stops the change: its error is the second value. A failed change writes no line.
pub(crate) fn record_row_change<T>(
    state_dir: &Path,
    on: bool,
    entry: &Entry,
    change: impl FnOnce() -> Result<T, String>,
) -> (Result<T, String>, Option<String>) {
    if !on {
        return (change(), None);
    }
    let lock = RecordLock::acquire(state_dir);
    let changed = change();
    if changed.is_err() {
        return (changed, None);
    }
    let failed = match lock {
        Ok(_lock) => write_line(state_dir, &timed_now(entry)).err(),
        Err(e) => Some(e),
    };
    (changed, failed)
}

/// `entry` timed now: called under the lock, so the lines stay in time order.
fn timed_now(entry: &Entry) -> Entry {
    let mut entry = entry.clone();
    let time = match &mut entry {
        Entry::Check(e) => &mut e.time,
        Entry::PersonalAdd(e) => &mut e.time,
        Entry::PersonalRemove(e) => &mut e.time,
    };
    *time = now();
    entry
}

/// Whether a check of the document `key` is in the index. No record (an index left by a record
/// deleted by hand counts for nothing), or an index that cannot be read, is no. The index is
/// replaced whole, so it is read without the lock.
pub(crate) fn has_document(state_dir: &Path, key: &str) -> bool {
    if !state_dir.is_absolute() || !state_dir.join(RECORD).exists() {
        return false;
    }
    let prefix = format!("{key}|");
    read_index(state_dir).is_ok_and(|index| index.keys().any(|k| k.starts_with(&prefix)))
}

/// Every entry of the record in order, and how many lines did not parse. No record yet is no
/// entries.
pub(crate) fn read_all(state_dir: &Path) -> Result<(Vec<Entry>, usize), String> {
    let path = state_dir.join(RECORD);
    if !path.exists() {
        return Ok((Vec::new(), 0));
    }
    let _lock = RecordLock::acquire(state_dir)?;
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut entries = Vec::new();
    let mut unparsed = 0;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        match serde_json::from_str(line) {
            Ok(entry) => entries.push(entry),
            Err(_) => unparsed += 1,
        }
    }
    Ok((entries, unparsed))
}

/// The local time, `2026-12-02T15:40:11+09:00`.
pub(crate) fn now() -> String {
    jiff::Zoned::now()
        .strftime("%Y-%m-%dT%H:%M:%S%:z")
        .to_string()
}

/// Appends `entry` as one line. The caller holds the lock.
fn write_line(state_dir: &Path, entry: &Entry) -> Result<(), String> {
    let mut line = serde_json::to_string(entry).map_err(|e| e.to_string())?;
    line.push('\n');
    let path = state_dir.join(RECORD);
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    // A personal row's line can hold its sentence: only the owner may read the record.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&path).map_err(fail)?;
    file.write_all(line.as_bytes()).map_err(fail)
}

/// The index; none yet, or one that does not parse, is empty (the next checks rebuild it).
fn read_index(state_dir: &Path) -> Result<BTreeMap<String, Last>, String> {
    let path = state_dir.join(INDEX);
    match fs::read(&path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_default()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Replaces the index whole, so a reader never sees half of one. The caller holds the lock.
fn write_index(state_dir: &Path, index: &BTreeMap<String, Last>) -> Result<(), String> {
    let path = state_dir.join(INDEX);
    let new = state_dir.join("index.json.new");
    let bytes = serde_json::to_vec(index).map_err(|e| e.to_string())?;
    fs::write(&new, bytes).map_err(|e| format!("{}: {e}", new.display()))?;
    fs::rename(&new, &path).map_err(|e| format!("{}: {e}", path.display()))
}

/// The record's writer lock, held while it lives. The lock file is never removed.
struct RecordLock(File);

impl RecordLock {
    /// Makes the state folder if needed and waits for the lock, up to 10 seconds. A state
    /// folder that is not an absolute path (a relative `XDG_STATE_HOME`, or neither it nor
    /// `HOME` set) is refused: it would put a record in whatever folder the program runs in.
    fn acquire(state_dir: &Path) -> Result<RecordLock, String> {
        if !state_dir.is_absolute() {
            return Err(format!(
                "{}: not an absolute path (set XDG_STATE_HOME or HOME)",
                state_dir.display()
            ));
        }
        fs::create_dir_all(state_dir).map_err(|e| format!("{}: {e}", state_dir.display()))?;
        let path = state_dir.join(LOCK);
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match file.try_lock_exclusive() {
                Ok(()) => return Ok(RecordLock(file)),
                Err(e) if crate::lists::lock_is_busy(&e) && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) if crate::lists::lock_is_busy(&e) => {
                    return Err(format!("{}: still locked after 10 seconds", path.display()));
                }
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
    }
}

impl Drop for RecordLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    use crate::lists::{self, ListOptions};
    use silverplate_core::{check, Language};
    use tempfile::TempDir;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// The lists of `cfg`: the default pack `demo` (재고 to explain, 플릿 to replace), reader
    /// `r` when chosen, and `personal` as the personal rows (CSV rows without the header).
    fn loaded(cfg: &Path, reader: Option<&str>, personal: &str) -> Loaded {
        write(
            &cfg.join("config.toml"),
            "default_packs = [\"packs/demo\"]\n",
        );
        write(
            &cfg.join("packs/demo/pack.toml"),
            "name = \"demo\"\nlists = [\"terms.csv\"]\n",
        );
        write(
            &cfg.join("packs/demo/terms.csv"),
            "term,regex,gloss,action\n재고,,창고에 남은 물건,explain\n플릿,,전장비,replace\n",
        );
        write(
            &cfg.join("readers/r/pack.toml"),
            "name = \"r\"\nlists = [\"terms.csv\"]\n",
        );
        write(
            &cfg.join("readers/r/terms.csv"),
            "term,regex,gloss,action\n문장,,,explain\n",
        );
        write(
            &cfg.join("personal/terms.csv"),
            &format!("term,regex,gloss,action,source\n{personal}"),
        );
        lists::load(&ListOptions {
            config_dir: cfg.to_path_buf(),
            project_dir: None,
            default_packs: true,
            extra_terms: vec![],
            reader: reader.map(String::from),
            packs: vec![],
            language: Some(Language::Korean),
            personal_dir: Some(cfg.join("personal")),
        })
        .unwrap()
    }

    /// Checks `text` as Markdown against `l` and records it under `doc` in `state`.
    fn record(state: &Path, doc: Option<&str>, text: &str, l: &Loaded) -> Recorded {
        let found = check(text, Format::Markdown, &l.terms).unwrap();
        let input = CheckInput {
            via: Via::Cli,
            doc: doc.map(String::from),
            text,
            format: Format::Markdown,
            loaded: l,
            findings: &found,
            model: None,
        };
        record_check(state, &input).unwrap()
    }

    fn lines(state: &Path) -> Vec<String> {
        fs::read_to_string(state.join("record.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    fn checks(state: &Path) -> Vec<CheckEntry> {
        let (entries, unparsed) = read_all(state).unwrap();
        assert_eq!(unparsed, 0);
        entries
            .into_iter()
            .map(|e| match e {
                Entry::Check(c) => c,
                other => panic!("not a check: {other:?}"),
            })
            .collect()
    }

    fn short_hex(s: &str) -> bool {
        s.len() == 16
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }

    #[test]
    fn normalize_model_trims_lowercases_and_cuts() {
        assert_eq!(
            normalize_model("  Claude-Opus-5-5 "),
            Some("claude-opus-5-5".to_string())
        );
        assert_eq!(normalize_model(""), None);
        assert_eq!(normalize_model("   "), None);
        assert_eq!(normalize_model(&"a".repeat(100)).unwrap().chars().count(), 64);
    }

    #[test]
    fn normalize_model_keeps_only_the_characters_of_a_model_name() {
        // A report made from the record may be published; a model name cannot carry markup or words.
        assert_eq!(normalize_model("Gemini 3 Pro"), Some("gemini-3-pro".to_string()));
        assert_eq!(normalize_model("org/model:v1.2@x+y_z"), Some("org/model:v1.2@x+y_z".to_string()));
        assert_eq!(normalize_model("a<b>[c](d)|e\n"), Some("abcde".to_string()));
        assert_eq!(normalize_model("<>"), None);
        assert_eq!(normalize_model("클로드"), None);
    }

    /// Records `text` under `doc` with `model`.
    fn record_with_model(state: &Path, doc: Option<&str>, text: &str, l: &Loaded, model: Option<&str>) {
        let found = check(text, Format::Markdown, &l.terms).unwrap();
        let input = CheckInput {
            via: Via::Cli,
            doc: doc.map(String::from),
            text,
            format: Format::Markdown,
            loaded: l,
            findings: &found,
            model: model.map(String::from),
        };
        record_check(state, &input).unwrap();
    }

    #[test]
    fn a_check_records_model_and_chars() {
        let t = TempDir::new().unwrap();
        let l = loaded(&t.path().join("cfg"), None, "");
        let state = t.path().join("state");
        record_with_model(&state, None, "가나다 abc", &l, Some("m1"));
        let [c] = checks(&state).try_into().unwrap();
        assert_eq!((c.model.as_deref(), c.chars), (Some("m1"), Some(7)));
    }

    #[test]
    fn a_check_without_model_writes_no_model_key() {
        let t = TempDir::new().unwrap();
        let l = loaded(&t.path().join("cfg"), None, "");
        let state = t.path().join("state");
        record_with_model(&state, None, "재고", &l, None);
        let written = fs::read_to_string(state.join("record.jsonl")).unwrap();
        assert!(!written.contains("\"model\""), "{written}");
    }

    #[test]
    fn an_old_line_without_the_new_fields_still_reads() {
        let line = r#"{"type":"check","v":1,"time":"2026-01-02T03:04:05Z","via":"cli","doc":null,"content":"0123456789abcdef","lists":"0123456789abcdef","main":"0123456789abcdef","reader":null,"packs":[],"language":"ko","skip_markers":0,"findings":[]}"#;
        let Entry::Check(c) = serde_json::from_str(line).unwrap() else {
            panic!("not a check");
        };
        assert_eq!((c.model, c.chars), (None, None));
    }

    #[test]
    fn summary_numbers_unchanged_by_the_new_fields() {
        let t = TempDir::new().unwrap();
        let l = loaded(&t.path().join("cfg"), None, "");
        let doc = doc_key_for_name("drafts/a.md");
        let run = |name: &str, model: Option<&str>| {
            let state = t.path().join(name);
            record_with_model(&state, Some(&doc), "재고 플릿\n", &l, model);
            record_with_model(&state, Some(&doc), "재고\n", &l, model);
            let (mut entries, _) = read_all(&state).unwrap();
            if model.is_none() {
                for e in &mut entries {
                    if let Entry::Check(c) = e {
                        c.chars = None;
                    }
                }
            }
            crate::summary::summarize_with(&entries, None, None)
        };
        assert_eq!(run("with", Some("m1")), run("without", None));
    }

    #[test]
    fn state_dir_follows_xdg_then_home() {
        let home = Path::new("/h");
        assert_eq!(
            state_dir_from(Some("/s"), home),
            PathBuf::from("/s/silverplate")
        );
        assert_eq!(
            state_dir_from(None, home),
            PathBuf::from("/h/.local/state/silverplate")
        );
        assert_eq!(
            state_dir_from(Some(""), home),
            PathBuf::from("/h/.local/state/silverplate")
        );
    }

    #[test]
    fn a_check_line_holds_no_text() {
        let t = TempDir::new().unwrap();
        let l = loaded(&t.path().join("cfg"), None, "");
        // The state folder does not exist yet: recording makes it.
        let state = t.path().join("state/silverplate");
        let doc = doc_key_for_name("drafts/a.md");
        assert_eq!(
            record(&state, Some(&doc), "비밀 문장 재고", &l),
            Recorded::Written
        );
        let written = fs::read_to_string(state.join("record.jsonl")).unwrap();
        assert!(!written.contains("비밀"), "{written}");
        assert!(!written.contains("문장"), "{written}");
        assert_eq!(written.lines().count(), 1, "{written}");
        let Entry::Check(c) = serde_json::from_str(written.trim_end()).unwrap() else {
            panic!("not a check: {written}");
        };
        assert_eq!(
            (c.v, c.via, c.doc.as_deref()),
            (1, Via::Cli, Some(doc.as_str()))
        );
        assert!(short_hex(&c.content), "{written}");
        assert!(short_hex(&c.lists), "{written}");
        assert!(short_hex(&c.main), "{written}");
        assert!(short_hex(&doc), "{doc}");
        assert_eq!(
            (c.reader, c.packs, c.language),
            (None, vec![], Some("ko".into()))
        );
        assert_eq!(
            c.findings,
            [FindingCount {
                pack: "demo".into(),
                term: "재고".into(),
                kind: "unexplained".into(),
                count: 1,
            }]
        );
        // The spec's field names, and nothing else.
        let value: serde_json::Value = serde_json::from_str(&written).unwrap();
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "chars",
                "content",
                "doc",
                "findings",
                "language",
                "lists",
                "main",
                "packs",
                "reader",
                "skip_markers",
                "time",
                "type",
                "v",
                "via"
            ]
        );
        assert_eq!(
            (&value["type"], &value["via"]),
            (&"check".into(), &"cli".into())
        );
    }

    #[test]
    fn findings_count_every_occurrence_by_pack_term_and_kind() {
        let t = TempDir::new().unwrap();
        let l = loaded(&t.path().join("cfg"), None, "");
        let state = t.path().join("state");
        let text = "가 **굵게** 플릿 플릿\n\n플릿\n";
        let found = check(text, Format::Org, &l.terms).unwrap();
        let input = CheckInput {
            via: Via::Cli,
            doc: None,
            text,
            format: Format::Org,
            loaded: &l,
            findings: &found,
            model: None,
        };
        record_check(&state, &input).unwrap();
        let [c] = checks(&state).try_into().unwrap();
        let count = |pack: &str, term: &str, kind: &str| {
            c.findings
                .iter()
                .find(|f| (f.pack.as_str(), f.term.as_str(), f.kind.as_str()) == (pack, term, kind))
                .map(|f| f.count)
        };
        assert_eq!(
            count("demo", "플릿", "replace"),
            Some(3),
            "{:?}",
            c.findings
        );
        assert_eq!(
            count("markup", "**", "markdown-leak"),
            Some(1),
            "{:?}",
            c.findings
        );
    }

    #[test]
    fn an_unchanged_check_is_not_written_again() {
        let t = TempDir::new().unwrap();
        let cfg = t.path().join("cfg");
        let l = loaded(&cfg, None, "");
        let state = t.path().join("state");
        let doc = doc_key_for_name("drafts/a.md");
        assert_eq!(record(&state, Some(&doc), "재고\n", &l), Recorded::Written);
        assert_eq!(
            record(&state, Some(&doc), "재고\n", &l),
            Recorded::Unchanged
        );
        assert_eq!(lines(&state).len(), 1);
        // New text writes again.
        assert_eq!(
            record(&state, Some(&doc), "재고 둘\n", &l),
            Recorded::Written
        );
        // So does a reader: it is another stream, with its own last check.
        let with_reader = loaded(&cfg, Some("r"), "");
        assert_eq!(
            record(&state, Some(&doc), "재고 둘\n", &with_reader),
            Recorded::Written
        );
        assert_eq!(
            record(&state, Some(&doc), "재고 둘\n", &with_reader),
            Recorded::Unchanged
        );
        assert_eq!(
            record(&state, Some(&doc), "재고 둘\n", &l),
            Recorded::Unchanged
        );
        // New lists in the same stream write again.
        let with_personal = loaded(&cfg, None, "활용하다,,쓰다,replace,Ann\n");
        assert_eq!(
            record(&state, Some(&doc), "재고 둘\n", &with_personal),
            Recorded::Written
        );
        assert_eq!(lines(&state).len(), 4);
        // Unnamed text has no stream: it is always written.
        assert_eq!(record(&state, None, "재고\n", &l), Recorded::Written);
        assert_eq!(record(&state, None, "재고\n", &l), Recorded::Written);
        assert_eq!(lines(&state).len(), 6);
        assert_eq!(checks(&state)[2].reader.as_deref(), Some("r"));
    }

    #[test]
    fn main_leaves_out_personal_rows() {
        let t = TempDir::new().unwrap();
        let cfg = t.path().join("cfg");
        let without = loaded(&cfg, None, "");
        let with = loaded(&cfg, None, "활용하다,,쓰다,replace,Ann 2026-12-02\n");
        assert_eq!(with.origin("활용하다"), Some("personal"));
        let state = t.path().join("state");
        record(&state, Some("d"), "재고\n", &without);
        record(&state, Some("d"), "재고\n", &with);
        let [a, b] = checks(&state).try_into().unwrap();
        assert_ne!(a.lists, b.lists);
        assert_eq!(a.main, b.main);
        // A reader changes both.
        record(&state, Some("d"), "재고\n", &loaded(&cfg, Some("r"), ""));
        let c = checks(&state).pop().unwrap();
        assert_ne!(c.lists, a.lists);
        assert_ne!(c.main, a.main);
    }

    #[test]
    fn main_is_the_lists_before_a_personal_row_takes_over_a_pack_row() {
        let t = TempDir::new().unwrap();
        let cfg = t.path().join("cfg");
        let without = loaded(&cfg, None, "");
        let with = loaded(&cfg, None, "재고,,재고 자산,replace,Ann 2026-12-02\n");
        assert_eq!(with.origin("재고"), Some("personal"));
        let state = t.path().join("state");
        record(&state, Some("d"), "재고\n", &without);
        record(&state, Some("d"), "재고\n", &with);
        let [a, b] = checks(&state).try_into().unwrap();
        assert_eq!(a.main, a.lists);
        assert_eq!(b.main, a.main);
        assert_ne!(b.lists, a.lists);
    }

    #[test]
    fn skip_markers_are_counted() {
        let t = TempDir::new().unwrap();
        let l = loaded(&t.path().join("cfg"), None, "");
        let state = t.path().join("state");
        record(
            &state,
            None,
            "재고\n<!-- silverplate: off -->\n재고\n<!-- silverplate: on -->\n",
            &l,
        );
        assert_eq!(checks(&state)[0].skip_markers, 2);
    }

    #[test]
    fn doc_keys_hash_the_canonical_path_or_the_name() {
        let t = TempDir::new().unwrap();
        write(&t.path().join("a/b.md"), "x");
        let direct = doc_key_for_path(&t.path().join("a/b.md"));
        assert!(short_hex(&direct), "{direct}");
        assert_eq!(doc_key_for_path(&t.path().join("a/../a/./b.md")), direct);
        assert_ne!(doc_key_for_path(&t.path().join("a/c.md")), direct);
        // A path that cannot be made canonical is keyed as given.
        assert_eq!(
            doc_key_for_path(Path::new("no/such.md")),
            doc_key_for_name("no/such.md")
        );
        assert_ne!(doc_key_for_name("a"), doc_key_for_name("b"));
    }

    #[test]
    fn a_document_is_known_by_its_checks_until_the_record_is_deleted() {
        let t = TempDir::new().unwrap();
        let l = loaded(&t.path().join("cfg"), None, "");
        let state = t.path().join("state");
        let name = doc_key_for_name("drafts/a.md");
        assert!(!has_document(&state, &name));
        record(&state, Some(&name), "재고\n", &l);
        assert!(has_document(&state, &name));
        assert!(!has_document(&state, &doc_key_for_name("drafts/b.md")));
        // A record deleted by hand leaves its index behind; record_check starts both again.
        fs::remove_file(state.join("record.jsonl")).unwrap();
        assert!(!has_document(&state, &name));
    }

    #[test]
    fn read_all_gives_every_entry_and_counts_the_lines_that_do_not_parse() {
        let t = TempDir::new().unwrap();
        let state = t.path().join("state");
        assert_eq!(read_all(&state).unwrap(), (vec![], 0));
        let add = Entry::PersonalAdd(PersonalAddEntry {
            v: 1,
            time: now(),
            term: "FEA".into(),
            kind: "keep".into(),
            use_words: None,
            scope: "reader:process-engineer".into(),
            doc: None,
            sentence: Some("FEA로 확인했다.".into()),
        });
        let remove = Entry::PersonalRemove(PersonalRemoveEntry {
            v: 1,
            time: now(),
            term: "FEA".into(),
            scope: "reader:process-engineer".into(),
        });
        append(&state, &add).unwrap();
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(state.join("record.jsonl"))
            .unwrap();
        std::io::Write::write_all(&mut file, b"{\"v\":1,\"type\":\"later\"}\nnot json\n").unwrap();
        append(&state, &remove).unwrap();
        assert_eq!(read_all(&state).unwrap(), (vec![add, remove], 2));
        let first: serde_json::Value = serde_json::from_str(&lines(&state)[0]).unwrap();
        assert_eq!(first["type"], "personal_add");
        assert_eq!(first["use"], serde_json::Value::Null);
        assert!(first.as_object().unwrap().contains_key("use"), "{first}");
    }

    #[test]
    fn a_deleted_record_is_started_again_with_its_index() {
        let t = TempDir::new().unwrap();
        let l = loaded(&t.path().join("cfg"), None, "");
        let state = t.path().join("state");
        let doc = doc_key_for_name("drafts/a.md");
        assert_eq!(record(&state, Some(&doc), "재고\n", &l), Recorded::Written);
        fs::remove_file(state.join("record.jsonl")).unwrap();
        // The index still has the stream's last check, but the record it described is gone.
        assert_eq!(record(&state, Some(&doc), "재고\n", &l), Recorded::Written);
        assert_eq!(lines(&state).len(), 1);
        assert_eq!(
            record(&state, Some(&doc), "재고\n", &l),
            Recorded::Unchanged
        );
    }

    /// A relative path that names `abs` from the current folder (on Windows, when both are
    /// on one drive).
    fn relative_to_cwd(abs: &Path) -> PathBuf {
        use std::path::Component::Normal;
        let cwd = std::env::current_dir().unwrap();
        let mut rel = PathBuf::new();
        for _ in cwd.components().filter(|c| matches!(c, Normal(_))) {
            rel.push("..");
        }
        for part in abs.components().filter(|c| matches!(c, Normal(_))) {
            rel.push(part);
        }
        rel
    }

    #[test]
    fn a_relative_state_folder_is_never_written() {
        let t = TempDir::new().unwrap();
        let l = loaded(&t.path().join("cfg"), None, "");
        let target = t.path().join("state");
        let state = relative_to_cwd(&target).join("silverplate");
        assert!(state.is_relative(), "{}", state.display());
        let found = check("재고\n", Format::Markdown, &l.terms).unwrap();
        let input = CheckInput {
            via: Via::Cli,
            doc: Some("d".into()),
            text: "재고\n",
            format: Format::Markdown,
            loaded: &l,
            findings: &found,
            model: None,
        };
        let e = record_check(&state, &input).unwrap_err();
        assert!(e.contains("not an absolute path"), "{e}");
        let remove = Entry::PersonalRemove(PersonalRemoveEntry {
            v: 1,
            time: now(),
            term: "FEA".into(),
            scope: "all".into(),
        });
        let e = append(&state, &remove).unwrap_err();
        assert!(e.contains("not an absolute path"), "{e}");
        assert!(!target.exists(), "a relative state folder was written");
    }

    #[cfg(unix)]
    #[test]
    fn the_record_is_for_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let t = TempDir::new().unwrap();
        let l = loaded(&t.path().join("cfg"), None, "");
        let mode = |state: &Path| {
            fs::metadata(state.join("record.jsonl"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        let state = t.path().join("checks");
        record(&state, Some("d"), "재고\n", &l);
        assert_eq!(mode(&state), 0o600, "{:o}", mode(&state));
        // A personal row's line, which can hold its sentence, starts a record the same way.
        let state = t.path().join("rows");
        let add = Entry::PersonalAdd(PersonalAddEntry {
            v: 1,
            time: now(),
            term: "FEA".into(),
            kind: "keep".into(),
            use_words: None,
            scope: "all".into(),
            doc: None,
            sentence: Some("FEA로 확인했다.".into()),
        });
        append(&state, &add).unwrap();
        assert_eq!(mode(&state), 0o600, "{:o}", mode(&state));
    }

    #[test]
    fn now_is_local_time_with_its_offset() {
        let time = now();
        let b = time.as_bytes();
        assert_eq!(time.len(), 25, "{time}");
        assert_eq!(
            (b[4], b[7], b[10], b[13], b[16], b[22]),
            (b'-', b'-', b'T', b':', b':', b':')
        );
        assert!(matches!(b[19], b'+' | b'-'), "{time}");
    }

    #[test]
    fn the_build_is_in_both_fingerprints() {
        // An install that matches differently must not look like the same lists: the index
        // would skip unchanged files, and findings the new build drops would count as accepted.
        let t = TempDir::new().unwrap();
        let l = loaded(&t.path().join("cfg"), None, "");
        assert!(!BUILD_ID.is_empty());
        assert_ne!(
            fingerprint_for(&l, &l.terms, "build a"),
            fingerprint_for(&l, &l.terms, "build b")
        );
        assert_eq!(
            fingerprint(&l, &l.terms),
            fingerprint_for(&l, &l.terms, BUILD_ID)
        );
    }

    fn add_line(term: &str) -> Entry {
        Entry::PersonalAdd(PersonalAddEntry {
            v: 1,
            time: now(),
            term: term.into(),
            kind: "keep".into(),
            use_words: None,
            scope: "all".into(),
            doc: None,
            sentence: None,
        })
    }

    fn added_terms(state: &Path) -> Vec<String> {
        let (entries, unparsed) = read_all(state).unwrap();
        assert_eq!(unparsed, 0);
        entries
            .into_iter()
            .map(|e| match e {
                Entry::PersonalAdd(a) => a.term,
                other => panic!("not a personal_add: {other:?}"),
            })
            .collect()
    }

    #[test]
    fn a_row_change_holds_the_record_until_its_line_is_written() {
        // A check that loads the changed rows waits for the lock, so its line comes after the
        // row's: otherwise a takeover is recorded before its add line and counts as accepted.
        let t = TempDir::new().unwrap();
        let state = t.path().join("state");
        let mut waiting = None;
        let (changed, failed) = record_row_change(&state, true, &add_line("FEA"), || {
            let (s, line) = (state.clone(), add_line("later"));
            waiting = Some(thread::spawn(move || append(&s, &line)));
            thread::sleep(Duration::from_millis(300));
            Ok::<_, String>(7)
        });
        waiting.unwrap().join().unwrap().unwrap();
        assert_eq!((changed, failed), (Ok(7), None));
        assert_eq!(added_terms(&state), ["FEA", "later"]);
    }

    #[test]
    fn a_failed_row_change_or_recording_off_writes_no_line() {
        let t = TempDir::new().unwrap();
        let state = t.path().join("state");
        let line = add_line("FEA");
        let failed_change = || Err::<(), _>("no".to_string());
        let (changed, failed) = record_row_change(&state, true, &line, failed_change);
        assert_eq!((changed, failed), (Err("no".to_string()), None));
        let (changed, failed) = record_row_change(&state, false, &line, || Ok::<_, String>(()));
        assert_eq!((changed, failed), (Ok(()), None));
        assert!(added_terms(&state).is_empty());
    }

    #[test]
    fn a_record_that_cannot_be_written_never_stops_the_row_change() {
        let state = Path::new("relative/state");
        let line = add_line("FEA");
        let (changed, failed) = record_row_change(state, true, &line, || Ok::<_, String>(1));
        assert_eq!(changed, Ok(1));
        let failed = failed.expect("the record's error");
        assert!(failed.contains("not an absolute path"), "{failed}");
        assert!(!state.exists());
    }
}
