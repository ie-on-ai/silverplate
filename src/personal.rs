//! The personal rows: corrections the user added after disagreeing with a finding. They live in
//! `<config>/personal/terms.csv` (all writing) and `<config>/personal/readers/<id>.csv`. The
//! files are small CSVs; a change keeps every other byte of the file as it was. Their lock is
//! `<state>/personal.lock`, so the folder holds nothing but the rows.
//!
//! A pack of the user's own is `<config>/personal/packs/<id>/`: a `pack.toml` holding its
//! name, and its rows in `terms.csv`. Its first row makes the pack and its last row, taken
//! away, removes it.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use fs2::FileExt;
use silverplate_core::{check, cli_view, Action, Format, Language, Term, TermList};

use crate::folders::Folders;
use crate::lists::{self, csv_field, ListOptions};
use crate::record::{self, Entry, PersonalAddEntry, PersonalRemoveEntry};

const COMMENT: &str =
    "# Personal rows: corrections added with silverplate personal add or add_personal_row.";
const HEADER: &str = "term,regex,gloss,action,source";
/// The lock of the personal files, in the state folder.
const LOCK: &str = "personal.lock";
/// Maximum byte length of a personal or voice-cluster regular expression.
pub(crate) const MAX_REGEX_BYTES: usize = 500;

/// What a personal row does with its term.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PersonalKind {
    /// The word is fine; stop flagging it.
    Keep,
    /// Say this instead.
    Replace(String),
    /// Ask to explain the word at its first use.
    Explain,
}

/// Who a personal row is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PersonalScope {
    All,
    Reader(String),
    /// One of the user's own packs, by its id.
    Pack(String),
}

impl PersonalScope {
    /// The scope as the record writes it: `all`, `reader:<id>` or `pack:<id>`.
    pub(crate) fn as_record(&self) -> String {
        match self {
            PersonalScope::All => "all".to_string(),
            PersonalScope::Reader(id) => format!("reader:{id}"),
            PersonalScope::Pack(id) => format!("pack:{id}"),
        }
    }

    /// The scope the record wrote as `text`.
    pub(crate) fn from_record(text: &str) -> PersonalScope {
        if let Some(id) = text.strip_prefix("reader:") {
            PersonalScope::Reader(id.to_string())
        } else if let Some(id) = text.strip_prefix("pack:") {
            PersonalScope::Pack(id.to_string())
        } else {
            PersonalScope::All
        }
    }
}

impl std::fmt::Display for PersonalScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PersonalScope::All => write!(f, "all writing"),
            PersonalScope::Reader(id) => write!(f, "reader {id}"),
            PersonalScope::Pack(id) => write!(f, "pack {id}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PersonalRow {
    pub term: String,
    pub regex: Option<String>,
    pub kind: PersonalKind,
    pub scope: PersonalScope,
    /// Who added it and when, e.g. `personal 2026-12-02`.
    pub source: String,
}

#[derive(Debug)]
pub(crate) struct Added {
    pub path: PathBuf,
    /// Whether a row of the same term was already there and was replaced.
    pub replaced: bool,
    /// Whether the row was the first of a pack of the user's own, which made the pack.
    pub created_pack: bool,
}

#[derive(Debug)]
pub(crate) struct Removed {
    pub path: PathBuf,
    /// Whether the row was the last of a pack of the user's own, which removed the pack.
    pub pack_removed: bool,
}

/// The findings of a row's term in a text, before and after the row.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Preview {
    pub before: usize,
    pub after: usize,
    /// Whether the lists in effect already have a row for the term.
    pub had_row: bool,
}

/// The local date as `YYYY-MM-DD`.
pub(crate) fn today() -> String {
    jiff::Zoned::now().strftime("%Y-%m-%d").to_string()
}

/// The file holding the rows of `scope`.
pub(crate) fn file_for(personal_dir: &Path, scope: &PersonalScope) -> PathBuf {
    match scope {
        PersonalScope::All => personal_dir.join("terms.csv"),
        PersonalScope::Reader(id) => personal_dir.join("readers").join(format!("{id}.csv")),
        PersonalScope::Pack(id) => personal_dir.join("packs").join(id).join(lists::OWN_PACK_ROWS),
    }
}

/// The name of a pack of the user's own, trimmed: not empty, no control character, at most
/// 60 characters.
pub(crate) fn check_pack_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("the pack name is empty".to_string());
    }
    if name.chars().any(char::is_control) {
        return Err("the pack name cannot hold a line break or a control character".to_string());
    }
    if name.chars().count() > 60 {
        return Err("the pack name is longer than 60 characters".to_string());
    }
    Ok(name.to_string())
}

/// The own pack a row is for: its name, and whether the row would make the pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PackTarget {
    pub name: String,
    pub new: bool,
}

/// The own pack `id` as a row for it finds it. A pack that does not exist yet needs
/// `pack_name`, and one that exists keeps the name it has.
pub(crate) fn pack_target(
    personal_dir: &Path,
    id: &str,
    pack_name: Option<&str>,
) -> Result<PackTarget, String> {
    let name = pack_name.map(check_pack_name).transpose()?;
    let known = lists::own_packs(&personal_dir.join("packs")).map_err(|e| e.to_string())?;
    match (known.into_iter().find(|p| p.id == id), name) {
        (Some(pack), Some(name)) if pack.name != name => Err(format!(
            "your pack `{id}` already exists, named \"{}\"; leave out pack_name to add to it, \
             or choose another id",
            pack.name
        )),
        (Some(pack), _) => Ok(PackTarget {
            name: pack.name,
            new: false,
        }),
        (None, Some(name)) => Ok(PackTarget { name, new: true }),
        (None, None) => Err(format!(
            "your pack `{id}` does not exist yet; give pack_name to create it"
        )),
    }
}

/// The own pack a new row is for. Its id must be a pack id that no pack of the
/// word lists has, unless the writer's own pack of that id exists already.
pub(crate) fn pack_for_new_row(
    id: &str,
    pack_name: Option<&str>,
    folders: &Folders,
) -> Result<PackTarget, String> {
    if !lists::valid_pack_id(id) {
        return Err(format!(
            "{id} is not a pack id: use lowercase Latin letters, digits and hyphens"
        ));
    }
    let own = lists::own_packs(&folders.own_packs_dir()).map_err(|e| e.to_string())?;
    if !own.iter().any(|p| p.id == id) {
        let (dir, _) = folders.lists_dir().map_err(|e| e.to_string())?;
        let taken = lists::pack_ids(&dir).map_err(|e| e.to_string())?;
        if taken.iter().any(|t| t == id) {
            return Err(format!(
                "{id} is the id of a pack in the word lists; choose another id"
            ));
        }
    }
    pack_target(&folders.personal_dir(), id, pack_name)
}

/// The `pack.toml` of the user's own pack `id`, named `name`. The `toml` crate writes it, so
/// any name reads back as it was given.
fn pack_toml(id: &str, name: &str) -> Result<String, String> {
    let mut table = toml::Table::new();
    table.insert("name".into(), toml::Value::String(id.into()));
    table.insert("display_name".into(), toml::Value::String(name.into()));
    table.insert(
        "lists".into(),
        toml::Value::Array(vec![toml::Value::String(lists::OWN_PACK_ROWS.into())]),
    );
    toml::to_string(&table).map_err(|e| format!("pack.toml of your pack `{id}`: {e}"))
}

/// Whether the `pack.toml` at `path` is one this program wrote for the pack `id`: its three
/// keys and nothing more. One the user made or changed by hand is theirs to remove.
fn wrote_pack_toml(path: &Path, id: &str) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(table) = text.parse::<toml::Table>() else {
        return false;
    };
    let Some(name) = table.get("display_name").and_then(toml::Value::as_str) else {
        return false;
    };
    pack_toml(id, name)
        .ok()
        .and_then(|ours| ours.parse::<toml::Table>().ok())
        .is_some_and(|ours| ours == table)
}

/// `keep FEA`, `재다 (계산·측정) → 측정하다`, `explain FEA`.
pub(crate) fn describe(row: &PersonalRow) -> String {
    match &row.kind {
        PersonalKind::Keep => format!("keep {}", row.term),
        PersonalKind::Replace(words) => format!("{} → {words}", row.term),
        PersonalKind::Explain => format!("explain {}", row.term),
    }
}

/// `given` as the lists read a term back: without the spaces around it (the CSV reader strips
/// Python's whitespace, `\x1c`-`\x1f` included). An empty term is refused.
pub(crate) fn normalize_term(given: &str) -> Result<String, String> {
    let term = given.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c));
    if term.is_empty() {
        return Err("the term is empty".to_string());
    }
    Ok(term.to_string())
}

/// Trim an optional regex; empty becomes `None`, line breaks and patterns past
/// `MAX_REGEX_BYTES` are refused.
pub(crate) fn normalize_regex(given: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw) = given else {
        return Ok(None);
    };
    let pat = raw.trim();
    if pat.is_empty() {
        return Ok(None);
    }
    if pat.contains(['\n', '\r']) {
        return Err("the regex cannot hold a line break".to_string());
    }
    if pat.len() > MAX_REGEX_BYTES {
        return Err(format!(
            "the regex is longer than {MAX_REGEX_BYTES} bytes ({} bytes)",
            pat.len()
        ));
    }
    Ok(Some(pat.to_string()))
}

/// `<by> <YYYY-MM-DD>`: the `source` of a row added today.
pub(crate) fn source(by: &str) -> String {
    format!("{by} {}", today())
}

/// The kind named `keep`, `replace` or `explain`; `plain` is the wording of a replace row.
pub(crate) fn parse_kind(name: &str, plain: Option<&str>) -> Result<PersonalKind, String> {
    match name {
        "keep" => Ok(PersonalKind::Keep),
        "explain" => Ok(PersonalKind::Explain),
        "replace" => match plain.map(str::trim).filter(|p| !p.is_empty()) {
            Some(words) => Ok(PersonalKind::Replace(words.to_string())),
            None => Err("plain is required when kind is replace".to_string()),
        },
        other => Err(format!(
            "kind must be one of keep, replace, explain (got \"{other}\")"
        )),
    }
}

/// The kind as the record writes it, and the wording to use for a replace row.
pub(crate) fn kind_parts(kind: &PersonalKind) -> (&'static str, Option<String>) {
    match kind {
        PersonalKind::Keep => ("keep", None),
        PersonalKind::Replace(words) => ("replace", Some(words.clone())),
        PersonalKind::Explain => ("explain", None),
    }
}

/// The reader must be one of the readers the checks read.
pub(crate) fn check_reader(id: &str, folders: &Folders) -> Result<(), String> {
    let (dir, _) = folders.lists_dir().map_err(|e| e.to_string())?;
    let known = lists::readers(&dir).map_err(|e| e.to_string())?;
    if known.iter().any(|r| r.id == id) {
        return Ok(());
    }
    Err(if known.is_empty() {
        format!("unknown reader `{id}`; no readers are configured")
    } else {
        let ids: Vec<&str> = known.iter().map(|r| r.id.as_str()).collect();
        format!("unknown reader `{id}`; known readers: {}", ids.join(", "))
    })
}

/// The record's key of a document the caller gave, one rule for the command and the server:
/// the name, when a check was recorded under it (`check --document`, a check tool's
/// `document`); else the file's path, when it names a file; else the name.
pub(crate) fn document_key(document: &str, state_dir: &Path) -> String {
    let name = record::doc_key_for_name(document);
    if record::has_document(state_dir, &name) || !Path::new(document).is_file() {
        return name;
    }
    record::doc_key_for_path(Path::new(document))
}

/// The record's line for a row added; `sentence` stays in the record only.
pub(crate) fn add_entry(
    row: &PersonalRow,
    doc: Option<String>,
    sentence: Option<String>,
) -> Entry {
    let (kind, use_words) = kind_parts(&row.kind);
    Entry::PersonalAdd(PersonalAddEntry {
        v: 1,
        time: record::now(),
        term: row.term.clone(),
        kind: kind.to_string(),
        use_words,
        scope: row.scope.as_record(),
        doc,
        sentence,
    })
}

/// The record's line for a row removed.
pub(crate) fn remove_entry(term: &str, scope: &PersonalScope) -> Entry {
    Entry::PersonalRemove(PersonalRemoveEntry {
        v: 1,
        time: record::now(),
        term: term.to_string(),
        scope: scope.as_record(),
    })
}

/// What a preview says, for the file or text named `name`.
pub(crate) fn preview_message(row: &PersonalRow, name: &str, p: &Preview) -> String {
    let term = &row.term;
    if !p.had_row {
        return format!(
            "preview: \"{term}\" has no row yet; the new row would add {} findings in {name}",
            p.after
        );
    }
    let what = match &row.kind {
        PersonalKind::Keep => "would be removed".to_string(),
        PersonalKind::Replace(words) => format!("would suggest \"{words}\" instead"),
        PersonalKind::Explain => "would ask to explain it at first use".to_string(),
    };
    format!(
        "preview: {} findings of \"{term}\" in {name} {what}",
        p.before
    )
}

/// One line of `personal list`: `all writing: keep FEA (personal 2026-12-02)`.
pub(crate) fn listing(row: &PersonalRow) -> String {
    format!("{}: {} ({})", row.scope, describe(row), row.source)
}

/// What `personal list` says when there is no row.
pub(crate) fn none_yet(personal_dir: &Path) -> String {
    format!("no personal rows yet ({})", personal_dir.display())
}

/// `added to <path>: <describe> (<scope>)`, with a note when a row was replaced.
pub(crate) fn added_message(row: &PersonalRow, added: &Added) -> String {
    format!(
        "added to {}: {} ({}){}",
        added.path.display(),
        describe(row),
        row.scope,
        if added.replaced {
            "; it replaced the row of that term"
        } else {
            ""
        }
    )
}

/// The CSV line of a row, without its line end.
fn row_line(row: &PersonalRow) -> String {
    let (gloss, action) = match &row.kind {
        PersonalKind::Keep => ("", "keep"),
        PersonalKind::Replace(words) => (words.as_str(), "replace"),
        PersonalKind::Explain => ("", "explain"),
    };
    [
        row.term.as_str(),
        row.regex.as_deref().unwrap_or(""),
        gloss,
        action,
        row.source.as_str(),
    ]
        .iter()
        .map(|f| csv_field(f))
        .collect::<Vec<_>>()
        .join(",")
}

pub(crate) fn check_row(row: &PersonalRow) -> Result<(), String> {
    if row.term.trim().is_empty() {
        return Err("the term is empty".to_string());
    }
    if let PersonalKind::Replace(words) = &row.kind {
        if words.trim().is_empty() {
            return Err("the words to use instead are empty".to_string());
        }
    }
    let fields = [&row.term, &row.source];
    let words = match &row.kind {
        PersonalKind::Replace(w) => Some(w),
        _ => None,
    };
    for field in fields.into_iter().chain(words).chain(row.regex.as_ref()) {
        if field.contains(['\n', '\r']) {
            return Err("a row cannot hold a line break".to_string());
        }
    }
    if let Some(pat) = &row.regex {
        if pat.len() > MAX_REGEX_BYTES {
            return Err(format!(
                "the regex is longer than {MAX_REGEX_BYTES} bytes ({} bytes)",
                pat.len()
            ));
        }
        Term::compile("personal row", &row.term, pat).map_err(|e| e.to_string())?;
    }
    check_scope(&row.scope)
}

/// A reader id becomes a file name and a pack id a folder name, so each must be a plain id.
fn check_scope(scope: &PersonalScope) -> Result<(), String> {
    match scope {
        PersonalScope::All => {}
        PersonalScope::Reader(id) => {
            let plain = !id.is_empty()
                && id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
            if !plain {
                return Err(format!("`{id}` is not a reader id"));
            }
        }
        PersonalScope::Pack(id) => {
            if !lists::valid_pack_id(id) {
                return Err(format!(
                    "`{id}` is not a pack id; use lowercase letters, digits, `-` or `_`"
                ));
            }
        }
    }
    Ok(())
}

/// The first CSV field of a line, trimmed.
fn first_field(line: &str) -> String {
    let line = line.trim_start();
    let Some(quoted) = line.strip_prefix('"') else {
        return line.split(',').next().unwrap_or("").trim().to_string();
    };
    let mut field = String::new();
    let mut chars = quoted.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            if chars.peek() == Some(&'"') {
                chars.next();
                field.push('"');
                continue;
            }
            break;
        }
        field.push(c);
    }
    field.trim().to_string()
}

/// A line of the file, with its line end.
struct Line<'a> {
    text: &'a str,
    /// The line without its line end, and without a leading BOM.
    content: &'a str,
}

fn lines(text: &str) -> Vec<Line<'_>> {
    text.split_inclusive('\n')
        .enumerate()
        .map(|(i, text)| {
            let content = text.trim_end_matches(['\n', '\r']);
            let content = if i == 0 {
                content.strip_prefix('\u{feff}').unwrap_or(content)
            } else {
                content
            };
            Line { text, content }
        })
        .collect()
}

/// Where each data row's line is: (index of the line, its term). The first line that is not a
/// comment or blank is the header.
fn data_rows<'a>(lines: &[Line<'a>]) -> (bool, Vec<(usize, String)>) {
    let mut header = false;
    let mut rows = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let c = line.content;
        if c.trim().is_empty() || c.trim_start().starts_with('#') {
            continue;
        }
        if !header {
            header = true;
        } else {
            rows.push((i, first_field(c)));
        }
    }
    (header, rows)
}

fn same_term(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The text of `path` checked as a personal list; a missing file is empty text.
fn read_checked(path: &Path) -> Result<String, String> {
    if !path.exists() {
        return Ok(String::new());
    }
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{}: not UTF-8", path.display()))?;
    TermList::from_csv(&path.display().to_string(), &text).map_err(|e| e.to_string())?;
    Ok(text)
}

/// Holds `<state_dir>/personal.lock` while `body` reads and rewrites a file. The lock file is
/// never removed.
fn locked<T>(state_dir: &Path, body: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    fs::create_dir_all(state_dir).map_err(|e| format!("{}: {e}", state_dir.display()))?;
    let lock_path = state_dir.join(LOCK);
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("{}: {e}", lock_path.display()))?;
    lock.lock_exclusive()
        .map_err(|e| format!("{}: {e}", lock_path.display()))?;
    body()
}

/// Writes `text` to `path` through a temp file in the same folder.
fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    let folder = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder).map_err(fail)?;
    let tmp = folder.join(format!(
        ".{}.tmp{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("rows"),
        std::process::id()
    ));
    let mut file = File::create(&tmp).map_err(fail)?;
    file.write_all(text.as_bytes()).map_err(fail)?;
    file.sync_all().map_err(fail)?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        fail(e)
    })
}

/// Adds `row` to its file, or replaces the row of the same term (ASCII case aside) in place.
/// The term is written trimmed. The lock is taken in `state_dir`.
///
/// A row for a pack of the user's own that does not exist yet makes the pack, named
/// `pack_name`; that is all `pack_name` is for. The rows are written before the `pack.toml`,
/// so a pack that is listed always has its rows.
pub(crate) fn add(
    personal_dir: &Path,
    state_dir: &Path,
    row: &PersonalRow,
    pack_name: Option<&str>,
) -> Result<Added, String> {
    let row = &PersonalRow {
        term: normalize_term(&row.term)?,
        ..row.clone()
    };
    check_row(row)?;
    let path = file_for(personal_dir, &row.scope);
    locked(state_dir, || {
        // The `pack.toml` to write after the rows, for a pack this row makes.
        let mut new_pack: Option<(PathBuf, String)> = None;
        if let PersonalScope::Pack(id) = &row.scope {
            let target = pack_target(personal_dir, id, pack_name)?;
            if target.new {
                let toml_path = personal_dir.join("packs").join(id).join("pack.toml");
                new_pack = Some((toml_path, pack_toml(id, &target.name)?));
            }
        }
        let text = read_checked(&path)?;
        let all = lines(&text);
        let (header, rows) = data_rows(&all);
        let eol = match all.first() {
            Some(l) if l.text.ends_with("\r\n") => "\r\n",
            _ => "\n",
        };
        let existing = rows.iter().find(|(_, t)| same_term(t, &row.term));
        let mut out = String::new();
        if !header {
            // No header yet (a new file, or one of comments only).
            out.push_str(&text);
            if !text.is_empty() && !text.ends_with('\n') {
                out.push_str(eol);
            }
            if text.is_empty() {
                out.push_str(COMMENT);
                out.push_str(eol);
            }
            out.push_str(HEADER);
            out.push_str(eol);
            out.push_str(&row_line(row));
            out.push_str(eol);
        } else if let Some(&(at, _)) = existing {
            for (i, line) in all.iter().enumerate() {
                if i == at {
                    let end = &line.text[line.text.trim_end_matches(['\n', '\r']).len()..];
                    out.push_str(&row_line(row));
                    out.push_str(if end.is_empty() { eol } else { end });
                } else {
                    out.push_str(line.text);
                }
            }
        } else {
            out.push_str(&text);
            if !text.ends_with('\n') {
                out.push_str(eol);
            }
            out.push_str(&row_line(row));
            out.push_str(eol);
        }
        write_atomic(&path, &out)?;
        if let Some((toml_path, toml_text)) = &new_pack {
            write_atomic(toml_path, toml_text)?;
        }
        Ok(Added {
            path: path.clone(),
            replaced: existing.is_some(),
            created_pack: new_pack.is_some(),
        })
    })
}

/// Removes the row of `term` from the file of `scope`; every other line stays as it was. The
/// lock is taken in `state_dir`.
///
/// Taking the last row of a pack of the user's own removes the pack: its `pack.toml` and
/// `terms.csv`, and its folder when nothing else is in it. Another file there is left alone,
/// and so is a pack whose `pack.toml` this program did not write: it stays, with no rows.
pub(crate) fn remove(
    personal_dir: &Path,
    state_dir: &Path,
    term: &str,
    scope: &PersonalScope,
) -> Result<Removed, String> {
    let term = normalize_term(term)?;
    let term = term.as_str();
    check_scope(scope)?;
    let path = file_for(personal_dir, scope);
    if !path.exists() {
        return Err(format!(
            "{}: no row for \"{term}\" (no such file)",
            path.display()
        ));
    }
    locked(state_dir, || {
        let text = read_checked(&path)?;
        let all = lines(&text);
        let (_, rows) = data_rows(&all);
        let Some(&(at, _)) = rows.iter().find(|(_, t)| same_term(t, term)) else {
            return Err(format!("{}: no row for \"{term}\"", path.display()));
        };
        let out: String = all
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != at)
            .map(|(_, l)| l.text)
            .collect();
        // The row goes first, whatever comes after: no stop on the way brings it back.
        write_atomic(&path, &out)?;
        let mut pack_removed = false;
        if let (PersonalScope::Pack(id), 1) = (scope, rows.len()) {
            let folder = path.parent().unwrap_or(Path::new("."));
            let toml_path = folder.join("pack.toml");
            if wrote_pack_toml(&toml_path, id) {
                // The `pack.toml` goes before the rows' file, so a pack that is listed always
                // has that file.
                for file in [toml_path, path.clone()] {
                    fs::remove_file(&file).map_err(|e| format!("{}: {e}", file.display()))?;
                }
                // Only an empty folder goes; what else the user keeps there stays.
                let _ = fs::remove_dir(folder);
                pack_removed = true;
            }
        }
        Ok(Removed {
            path: path.clone(),
            pack_removed,
        })
    })
}

fn rows_of(path: &Path, scope: &PersonalScope) -> Result<Vec<PersonalRow>, String> {
    let text = read_checked(path)?;
    let terms =
        TermList::from_csv(&path.display().to_string(), &text).map_err(|e| e.to_string())?;
    Ok(terms
        .iter()
        .map(|t| PersonalRow {
            term: t.term.clone(),
            regex: (!t.regex.is_empty()).then(|| t.regex.clone()),
            kind: match t.action {
                Action::Keep => PersonalKind::Keep,
                Action::Replace => PersonalKind::Replace(t.gloss.clone()),
                Action::Explain => PersonalKind::Explain,
            },
            scope: scope.clone(),
            source: t.source.clone(),
        })
        .collect())
}

/// Every personal row: all writing first, then each reader's by id, then each of the user's
/// own packs' by id.
pub(crate) fn list(personal_dir: &Path) -> Result<Vec<PersonalRow>, String> {
    let mut rows = rows_of(&personal_dir.join("terms.csv"), &PersonalScope::All)?;
    let readers = personal_dir.join("readers");
    if readers.is_dir() {
        let entries = fs::read_dir(&readers).map_err(|e| format!("{}: {e}", readers.display()))?;
        let mut ids: Vec<String> = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", readers.display()))?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("csv") {
                if let Some(id) = path.file_stem().and_then(|s| s.to_str()) {
                    ids.push(id.to_string());
                }
            }
        }
        ids.sort();
        for id in ids {
            let scope = PersonalScope::Reader(id);
            rows.extend(rows_of(&file_for(personal_dir, &scope), &scope)?);
        }
    }
    for pack in lists::own_packs(&personal_dir.join("packs")).map_err(|e| e.to_string())? {
        let scope = PersonalScope::Pack(pack.id);
        rows.extend(rows_of(&file_for(personal_dir, &scope), &scope)?);
    }
    Ok(rows)
}

/// How many findings of `row`'s term `text` has now, and with `row` added; nothing is written.
/// `packs` are the packs the draft is checked with, so the count is that check's.
pub(crate) fn preview(
    folders: &Folders,
    row: &PersonalRow,
    text: &str,
    format: Format,
    language: Language,
    project_dir: Option<PathBuf>,
    packs: &[String],
) -> Result<Preview, String> {
    check_row(row)?;
    let reader = match &row.scope {
        PersonalScope::Reader(id) => Some(id.clone()),
        PersonalScope::All | PersonalScope::Pack(_) => None,
    };
    // A row for a pack of the user's own is counted with that pack in effect, once it exists.
    let mut packs = packs.to_vec();
    if let PersonalScope::Pack(id) = &row.scope {
        let exists = lists::own_packs(&folders.own_packs_dir())
            .map_err(|e| e.to_string())?
            .iter()
            .any(|p| &p.id == id);
        if exists && !packs.contains(id) {
            packs.push(id.clone());
        }
    }
    let loaded = folders
        .load(ListOptions {
            // Set by `Folders::load`.
            config_dir: PathBuf::new(),
            project_dir,
            default_packs: true,
            extra_terms: Vec::new(),
            reader,
            packs,
            language: Some(language),
            personal_dir: Some(folders.personal_dir()),
        })
        .map_err(|e| e.to_string())?;
    let count = |terms: &TermList| -> Result<usize, String> {
        let found = check(text, format, terms).map_err(|e| e.to_string())?;
        Ok(cli_view(&found)
            .filter(|f| same_term(&f.term, &row.term))
            .count())
    };
    let before = count(&loaded.terms)?;
    let own = lists::personal_rows(
        "the new row",
        &format!("{HEADER}\n{}\n", row_line(row)),
        &loaded.terms,
    )
    .map_err(|e| e.to_string())?;
    let mut with_row = loaded.terms.clone();
    with_row.overlay(own);
    Ok(Preview {
        before,
        after: count(&with_row)?,
        had_row: loaded.terms.iter().any(|t| same_term(&t.term, &row.term)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// A personal folder, and the state folder its lock goes in, apart.
    struct Folders {
        _t: TempDir,
        personal: PathBuf,
        state: PathBuf,
    }

    fn folders() -> Folders {
        let t = TempDir::new().unwrap();
        Folders {
            personal: t.path().join("personal"),
            state: t.path().join("state"),
            _t: t,
        }
    }

    fn row(term: &str, kind: PersonalKind, source: &str) -> PersonalRow {
        PersonalRow {
            term: term.to_string(),
            regex: None,
            kind,
            scope: PersonalScope::All,
            source: source.to_string(),
        }
    }

    #[test]
    fn add_creates_the_file_with_its_header() {
        let f = folders();
        let dir = &f.personal;
        let r = row(
            "재다 (계산·측정)",
            PersonalKind::Replace("계측하다".into()),
            "Ann 2026-12-02",
        );
        let added = add(dir, &f.state, &r, None).unwrap();
        assert!(!added.replaced);
        assert_eq!(added.path, dir.join("terms.csv"));
        assert_eq!(
            fs::read_to_string(&added.path).unwrap(),
            "# Personal rows: corrections added with silverplate personal add or add_personal_row.\n\
             term,regex,gloss,action,source\n\
             재다 (계산·측정),,계측하다,replace,Ann 2026-12-02\n"
        );
    }

    #[test]
    fn a_reader_row_goes_to_the_reader_file() {
        let f = folders();
        let mut r = row("FEA", PersonalKind::Keep, "Ann 2026-12-03");
        r.scope = PersonalScope::Reader("process-engineer".into());
        let added = add(&f.personal, &f.state, &r, None).unwrap();
        assert_eq!(added.path, f.personal.join("readers/process-engineer.csv"));
        let listed = list(&f.personal).unwrap();
        assert_eq!(listed, vec![r]);
        let mut bad = row("FEA", PersonalKind::Keep, "x");
        bad.scope = PersonalScope::Reader("../x".into());
        assert!(add(&f.personal, &f.state, &bad, None)
            .unwrap_err()
            .contains("not a reader id"));
    }

    #[test]
    fn adding_the_same_term_replaces_it() {
        let f = folders();
        add(
            &f.personal,
            &f.state,
            &row("FEA", PersonalKind::Keep, "Ann 2026-12-02"),
            None,
        )
        .unwrap();
        add(
            &f.personal,
            &f.state,
            &row("Other", PersonalKind::Explain, "Ann 2026-12-02"),
            None,
        )
        .unwrap();
        let again = row("fea", PersonalKind::Explain, "Ann 2026-12-03");
        let added = add(&f.personal, &f.state, &again, None).unwrap();
        assert!(added.replaced);
        let listed = list(&f.personal).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0], again);
    }

    #[test]
    fn remove_keeps_every_other_line() {
        let f = folders();
        fs::create_dir_all(&f.personal).unwrap();
        let path = f.personal.join("terms.csv");
        let text = "\u{feff}# mine\r\nterm,regex,gloss,action,source\r\nA,,,keep,x\r\n# note\r\n\"B, b\",,,explain,x\r\nC,,use c,replace,x";
        fs::write(&path, text).unwrap();
        remove(&f.personal, &f.state, "B", &PersonalScope::All).unwrap_err();
        remove(&f.personal, &f.state, "b, b", &PersonalScope::All).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "\u{feff}# mine\r\nterm,regex,gloss,action,source\r\nA,,,keep,x\r\n# note\r\nC,,use c,replace,x"
        );
        remove(&f.personal, &f.state, "a", &PersonalScope::All).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "\u{feff}# mine\r\nterm,regex,gloss,action,source\r\n# note\r\nC,,use c,replace,x"
        );
    }

    #[test]
    fn removing_a_missing_row_is_an_error_naming_the_file() {
        let f = folders();
        let e = remove(&f.personal, &f.state, "FEA", &PersonalScope::All).unwrap_err();
        assert!(e.contains("terms.csv"), "{e}");
        add(&f.personal, &f.state, &row("A", PersonalKind::Keep, "x"), None).unwrap();
        let e = remove(&f.personal, &f.state, "FEA", &PersonalScope::All).unwrap_err();
        assert!(e.contains("terms.csv") && e.contains("FEA"), "{e}");
    }

    #[test]
    fn a_malformed_personal_file_is_an_error_naming_it() {
        let f = folders();
        fs::create_dir_all(&f.personal).unwrap();
        let path = f.personal.join("terms.csv");
        fs::write(&path, "term,regex,gloss,action,source\nA,,,sometimes,x\n").unwrap();
        let before = fs::read_to_string(&path).unwrap();
        let e = add(&f.personal, &f.state, &row("B", PersonalKind::Keep, "x"), None).unwrap_err();
        assert!(e.contains("terms.csv"), "{e}");
        assert!(list(&f.personal).unwrap_err().contains("terms.csv"));
        assert!(remove(&f.personal, &f.state, "A", &PersonalScope::All)
            .unwrap_err()
            .contains("terms.csv"));
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn a_row_with_a_line_break_is_refused() {
        let f = folders();
        let r = row("A", PersonalKind::Replace("x\ny".into()), "s");
        assert!(add(&f.personal, &f.state, &r, None).is_err());
        assert!(!f.personal.join("terms.csv").exists());
    }

    #[test]
    fn a_term_is_trimmed_and_an_empty_one_refused() {
        let f = folders();
        let added = add(
            &f.personal,
            &f.state,
            &row(" FEA \t", PersonalKind::Keep, "x"),
            None,
        )
        .unwrap();
        let text = fs::read_to_string(&added.path).unwrap();
        assert!(text.ends_with("\nFEA,,,keep,x\n"), "{text}");
        // The trimmed term is the one the next add and the removal find.
        assert!(
            add(
                &f.personal,
                &f.state,
                &row("fea ", PersonalKind::Explain, "x")
            , None)
            .unwrap()
            .replaced
        );
        remove(&f.personal, &f.state, "  FEA", &PersonalScope::All).unwrap();
        assert_eq!(list(&f.personal).unwrap(), vec![]);
        for blank in ["", " \t "] {
            let e = add(&f.personal, &f.state, &row(blank, PersonalKind::Keep, "x"), None).unwrap_err();
            assert_eq!(e, "the term is empty");
            let e = remove(&f.personal, &f.state, blank, &PersonalScope::All).unwrap_err();
            assert_eq!(e, "the term is empty");
        }
    }

    #[test]
    fn a_field_starting_with_a_hash_is_quoted_so_it_is_no_comment() {
        let f = folders();
        let tag = row("#태그", PersonalKind::Keep, "x");
        let added = add(&f.personal, &f.state, &tag, None).unwrap();
        let words = row("태그", PersonalKind::Replace("#꼬리표".into()), "x");
        add(&f.personal, &f.state, &words, None).unwrap();
        let text = fs::read_to_string(&added.path).unwrap();
        assert!(
            text.ends_with("\n\"#태그\",,,keep,x\n태그,,\"#꼬리표\",replace,x\n"),
            "{text}"
        );
        assert_eq!(list(&f.personal).unwrap(), vec![tag.clone(), words]);
        // The lists load it too: the personal rows are written again as CSV on the way.
        let own = lists::personal_rows("p", &text, &TermList::new()).unwrap();
        let terms: Vec<&str> = own.iter().map(|r| r.term.as_str()).collect();
        assert_eq!(terms, ["#태그", "태그"]);
        remove(&f.personal, &f.state, "#태그", &PersonalScope::All).unwrap();
        assert_eq!(list(&f.personal).unwrap().len(), 1);
    }

    /// The names in `dir`, sorted.
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_lock_is_in_the_state_folder_and_the_personal_folder_holds_only_rows() {
        let f = folders();
        let mut for_reader = row("FEA", PersonalKind::Keep, "x");
        for_reader.scope = PersonalScope::Reader("pe".into());
        add(&f.personal, &f.state, &for_reader, None).unwrap();
        add(&f.personal, &f.state, &row("FEA", PersonalKind::Keep, "x"), None).unwrap();
        add(
            &f.personal,
            &f.state,
            &row("BH", PersonalKind::Explain, "x"),
            None,
        )
        .unwrap();
        remove(&f.personal, &f.state, "FEA", &PersonalScope::All).unwrap();
        assert_eq!(names(&f.personal), ["readers", "terms.csv"]);
        assert_eq!(names(&f.personal.join("readers")), ["pe.csv"]);
        assert_eq!(names(&f.state), ["personal.lock"]);
        // An add that fails leaves nothing in the personal folder either.
        let f = folders();
        fs::create_dir_all(&f.personal).unwrap();
        fs::write(
            f.personal.join("terms.csv"),
            "term,regex,gloss,action,source\nA,,,sometimes,x\n",
        )
        .unwrap();
        add(&f.personal, &f.state, &row("B", PersonalKind::Keep, "x"), None).unwrap_err();
        assert_eq!(names(&f.personal), ["terms.csv"]);
    }

    /// A keep row for the own pack `blog`.
    fn pack_row(term: &str) -> PersonalRow {
        PersonalRow {
            scope: PersonalScope::Pack("blog".into()),
            ..row(term, PersonalKind::Keep, "me 2026-12-02")
        }
    }

    fn blog() -> PersonalScope {
        PersonalScope::Pack("blog".into())
    }

    #[test]
    fn the_first_row_of_a_pack_creates_it_with_its_name() {
        let f = folders();
        let name = "블로그 \"초안\"";
        let added = add(&f.personal, &f.state, &pack_row("FEA"), Some(name)).unwrap();
        assert!(added.created_pack);
        assert_eq!(added.path, f.personal.join("packs/blog/terms.csv"));
        assert_eq!(file_for(&f.personal, &blog()), added.path);
        let found = lists::own_packs(&f.personal.join("packs")).unwrap();
        assert_eq!(
            found
                .iter()
                .map(|p| (p.id.as_str(), p.name.as_str()))
                .collect::<Vec<_>>(),
            [("blog", name)]
        );
        let text = fs::read_to_string(&added.path).unwrap();
        assert!(text.ends_with("term,regex,gloss,action,source\nFEA,,,keep,me 2026-12-02\n"), "{text}");
        // The pack it made is one the lists load when it is named.
        let loaded = lists::load(&ListOptions {
            config_dir: f.personal.join("no-lists"),
            project_dir: None,
            default_packs: false,
            extra_terms: Vec::new(),
            reader: None,
            packs: vec!["blog".into()],
            language: None,
            personal_dir: Some(f.personal.clone()),
        })
        .unwrap();
        assert_eq!(loaded.terms.iter().map(|t| t.term.as_str()).collect::<Vec<_>>(), ["FEA"]);
        // A second row adds to it and makes nothing.
        let more = add(&f.personal, &f.state, &pack_row("BH"), None).unwrap();
        assert!(!more.created_pack && !more.replaced);
        assert_eq!(names(&f.personal.join("packs/blog")), ["pack.toml", "terms.csv"]);
    }

    #[test]
    fn a_row_for_a_pack_that_does_not_exist_needs_its_name() {
        let f = folders();
        let e = add(&f.personal, &f.state, &pack_row("FEA"), None).unwrap_err();
        assert_eq!(e, "your pack `blog` does not exist yet; give pack_name to create it");
        assert!(!f.personal.join("packs/blog").exists());
        // A name that cannot be used makes nothing either.
        add(&f.personal, &f.state, &pack_row("FEA"), Some("  ")).unwrap_err();
        assert!(!f.personal.join("packs/blog").exists());
        // An id that is no pack id never reaches the folder.
        let mut bad = pack_row("FEA");
        bad.scope = PersonalScope::Pack("../x".into());
        let e = add(&f.personal, &f.state, &bad, Some("x")).unwrap_err();
        assert!(e.contains("not a pack id"), "{e}");
    }

    #[test]
    fn an_existing_pack_keeps_its_name() {
        let f = folders();
        add(&f.personal, &f.state, &pack_row("FEA"), Some("블로그")).unwrap();
        let e = add(&f.personal, &f.state, &pack_row("BH"), Some("blog posts")).unwrap_err();
        assert_eq!(
            e,
            "your pack `blog` already exists, named \"블로그\"; leave out pack_name to add to \
             it, or choose another id"
        );
        add(&f.personal, &f.state, &pack_row("BH"), None).unwrap();
        // Its own name is no other name.
        add(&f.personal, &f.state, &pack_row("CD"), Some(" 블로그 ")).unwrap();
        assert_eq!(list(&f.personal).unwrap().len(), 3);
    }

    #[test]
    fn removing_the_last_row_removes_the_pack() {
        let f = folders();
        add(&f.personal, &f.state, &pack_row("FEA"), Some("블로그")).unwrap();
        add(&f.personal, &f.state, &pack_row("BH"), None).unwrap();
        let first = remove(&f.personal, &f.state, "FEA", &blog()).unwrap();
        assert!(!first.pack_removed);
        assert_eq!(first.path, f.personal.join("packs/blog/terms.csv"));
        let last = remove(&f.personal, &f.state, "BH", &blog()).unwrap();
        assert!(last.pack_removed);
        assert!(!f.personal.join("packs/blog").exists());
        assert!(lists::own_packs(&f.personal.join("packs")).unwrap().is_empty());
        // The last row of another file removes no file.
        add(&f.personal, &f.state, &row("A", PersonalKind::Keep, "x"), None).unwrap();
        let all = remove(&f.personal, &f.state, "A", &PersonalScope::All).unwrap();
        assert!(!all.pack_removed);
        assert!(f.personal.join("terms.csv").is_file());
    }

    #[test]
    fn removing_the_last_row_leaves_a_folder_holding_other_files() {
        let f = folders();
        add(&f.personal, &f.state, &pack_row("FEA"), Some("블로그")).unwrap();
        fs::write(f.personal.join("packs/blog/notes.txt"), "mine").unwrap();
        let last = remove(&f.personal, &f.state, "FEA", &blog()).unwrap();
        assert!(last.pack_removed);
        assert_eq!(names(&f.personal.join("packs/blog")), ["notes.txt"]);
    }

    #[test]
    fn removing_the_last_row_of_a_hand_made_pack_keeps_the_pack() {
        // Its pack.toml is not one this program wrote: it holds a key of the user's.
        let f = folders();
        let dir = f.personal.join("packs/blog");
        fs::create_dir_all(&dir).unwrap();
        let toml = "name = \"blog\"\ndisplay_name = \"블로그\"\nlists = [\"terms.csv\"]\nguide = \"guide.md\"\n";
        fs::write(dir.join("pack.toml"), toml).unwrap();
        fs::write(dir.join("guide.md"), "mine").unwrap();
        add(&f.personal, &f.state, &pack_row("FEA"), None).unwrap();
        let last = remove(&f.personal, &f.state, "FEA", &blog()).unwrap();
        assert!(!last.pack_removed);
        assert_eq!(fs::read_to_string(dir.join("pack.toml")).unwrap(), toml);
        assert_eq!(names(&dir), ["guide.md", "pack.toml", "terms.csv"]);
        assert!(list(&f.personal).unwrap().is_empty());
        // The pack is still there to add to, without a name.
        add(&f.personal, &f.state, &pack_row("BH"), None).unwrap();
        assert_eq!(list(&f.personal).unwrap().len(), 1);
    }

    #[test]
    fn list_shows_pack_rows_after_readers() {
        let f = folders();
        add(&f.personal, &f.state, &pack_row("FEA"), Some("블로그")).unwrap();
        let mut for_reader = row("FEA", PersonalKind::Keep, "x");
        for_reader.scope = PersonalScope::Reader("pe".into());
        add(&f.personal, &f.state, &for_reader, None).unwrap();
        add(&f.personal, &f.state, &row("FEA", PersonalKind::Keep, "x"), None).unwrap();
        let scopes: Vec<String> = list(&f.personal)
            .unwrap()
            .iter()
            .map(|r| r.scope.as_record())
            .collect();
        assert_eq!(scopes, ["all", "reader:pe", "pack:blog"]);
        assert_eq!(blog().to_string(), "pack blog");
    }

    #[test]
    fn a_pack_name_is_one_short_line() {
        for bad in ["", "  ", "a\nb", "a\u{7}b", &"가".repeat(61)] {
            assert!(check_pack_name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(check_pack_name(" 연구 발표 ").unwrap(), "연구 발표");
        assert_eq!(check_pack_name(&"가".repeat(60)).unwrap().chars().count(), 60);
    }

    #[test]
    fn describe_reads_like_the_command() {
        let r = |k| row("재다 (계산·측정)", k, "s");
        assert_eq!(
            describe(&r(PersonalKind::Replace("측정하다".into()))),
            "재다 (계산·측정) → 측정하다"
        );
        assert_eq!(describe(&row("FEA", PersonalKind::Keep, "s")), "keep FEA");
        assert_eq!(
            describe(&row("FEA", PersonalKind::Explain, "s")),
            "explain FEA"
        );
    }

    #[test]
    fn regex_round_trips_through_add_list_preview_check_and_remove() {
        let f = folders();
        let ko_rx = r"활용(?:하[고면서는기지]|한|할|함|해[서요]?|했(?:습니다|다)?|합니)";
        let en_rx = r"provid(?:e[ds]?|ing)\b";
        let mut ko = row("활용하다", PersonalKind::Replace("쓰다".into()), "voice 2026-12-19");
        ko.regex = Some(ko_rx.into());
        ko.scope = PersonalScope::Pack("my-voice".into());
        let mut en = row("provide", PersonalKind::Replace("give".into()), "voice 2026-12-19");
        en.regex = Some(en_rx.into());
        en.scope = PersonalScope::Pack("my-voice".into());

        // Add a sibling row first to confirm remove keeps other lines byte-for-byte.
        let mut other = row("keep-me", PersonalKind::Keep, "me 2026-12-19");
        other.scope = PersonalScope::Pack("my-voice".into());
        add(&f.personal, &f.state, &other, Some("My voice")).unwrap();
        let added = add(&f.personal, &f.state, &ko, None).unwrap();
        add(&f.personal, &f.state, &en, None).unwrap();

        let listed = list(&f.personal).unwrap();
        assert_eq!(listed, vec![other, ko.clone(), en.clone()]);

        // Preview matches live checks on inflected KO and EN forms.
        let config = f._t.path().join("config");
        fs::create_dir_all(config.join("packs/empty")).unwrap();
        fs::write(config.join("config.toml"), "default_packs = []\n").unwrap();
        let app_folders = crate::folders::Folders::local(config);
        // Copy personal rows into app_folders.personal_dir() for preview check.
        let preview_ko = preview(
            &app_folders,
            &ko,
            "도구를 활용해 보고서도 활용했습니다.",
            Format::Markdown,
            Language::Korean,
            None,
            &[],
        )
        .unwrap();
        assert_eq!(preview_ko.before, 0);
        assert_eq!(preview_ko.after, 1);

        let loaded = lists::load(&ListOptions {
            config_dir: f.personal.join("no-lists"),
            project_dir: None,
            default_packs: false,
            extra_terms: Vec::new(),
            reader: None,
            packs: vec!["my-voice".into()],
            language: None,
            personal_dir: Some(f.personal.clone()),
        })
        .unwrap();
        let ko_found = check("도구를 활용해 보고서도 활용했습니다.", Format::Markdown, &loaded.terms).unwrap();
        assert_eq!(ko_found.len(), 2, "{ko_found:?}");
        let en_found = check("We provide logs and provided summaries.", Format::Markdown, &loaded.terms).unwrap();
        assert_eq!(en_found.len(), 2, "{en_found:?}");

        let before_rm = fs::read_to_string(&added.path).unwrap();
        remove(&f.personal, &f.state, "provide", &PersonalScope::Pack("my-voice".into())).unwrap();
        let after_rm = fs::read_to_string(&added.path).unwrap();
        let expected: String = before_rm
            .split_inclusive('\n')
            .filter(|l| !l.starts_with("provide,"))
            .collect();
        assert_eq!(after_rm, expected);
    }

    #[test]
    fn invalid_or_oversized_regex_is_refused_without_touching_disk() {
        let f = folders();
        let mut bad = row("활용하다", PersonalKind::Replace("쓰다".into()), "voice 2026-12-19");
        bad.regex = Some("(unclosed".into());
        assert!(add(&f.personal, &f.state, &bad, None).is_err());
        assert!(!f.personal.join("terms.csv").exists());

        let mut too_long = row("a", PersonalKind::Replace("b".into()), "voice 2026-12-19");
        too_long.regex = Some("a".repeat(MAX_REGEX_BYTES + 1));
        assert!(add(&f.personal, &f.state, &too_long, None).is_err());
        assert!(!f.personal.join("terms.csv").exists());

        let mut newline = row("a", PersonalKind::Replace("b".into()), "voice 2026-12-19");
        newline.regex = Some("a\nb".into());
        assert!(add(&f.personal, &f.state, &newline, None).is_err());
        assert!(!f.personal.join("terms.csv").exists());

        assert_eq!(normalize_regex(None).unwrap(), None);
        assert_eq!(normalize_regex(Some("   ")).unwrap(), None);
        assert_eq!(normalize_regex(Some(" foo ")).unwrap().as_deref(), Some("foo"));
        assert!(normalize_regex(Some(&"a".repeat(MAX_REGEX_BYTES))).unwrap().is_some());
        assert!(normalize_regex(Some(&"a".repeat(MAX_REGEX_BYTES + 1))).is_err());
        assert!(normalize_regex(Some("a\rb")).is_err());
    }
}
