//! Reads the user config, packs, the project file and CSV lists from disk.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use silverplate_core::{detect_language, Action, Audience, Format, Language, Scope, TermList};

pub struct ListOptions {
    pub config_dir: PathBuf,
    pub project_dir: Option<PathBuf>,
    pub default_packs: bool,
    pub extra_terms: Vec<PathBuf>,
    pub reader: Option<String>,
    /// Ids of packs chosen by name (`named_packs` in `config.toml`), in order, without
    /// repeats. Only the guide paths choose any; the checks pass none. The project file's
    /// `chosen_packs` come before them.
    pub packs: Vec<String>,
    /// The document's language: a pack whose `language` is the other one loads nothing.
    /// `None` loads every pack.
    pub language: Option<Language>,
    /// The user's personal rows: `terms.csv`, and `readers/<id>.csv` for the reader. They
    /// load last, and only when the default packs load.
    pub personal_dir: Option<PathBuf>,
}

/// A pack listed in `config.toml`'s `named_packs`: loaded only when chosen by its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedPack {
    /// The last part of its path.
    pub id: String,
    /// The pack's `display_name`, or the id when there is none.
    pub name: String,
    pub dir: PathBuf,
    /// The pack's `register`; false when it is missing or its `pack.toml` cannot be read.
    pub register: bool,
    /// The pack's `language`; `None` (both languages) when it is missing, not `ko` or `en`,
    /// or its `pack.toml` cannot be read.
    pub language: Option<Language>,
}

/// The pack's and the document's language when a pack for `pack` documents does not serve a
/// document in `document`; `None` when it does. `None` on either side means both languages.
fn other_language(
    pack: Option<Language>,
    document: Option<Language>,
) -> Option<(Language, Language)> {
    match (pack, document) {
        (Some(pack), Some(document)) if pack != document => Some((pack, document)),
        _ => None,
    }
}

impl NamedPack {
    /// Whether the pack loads for a document in `language`; with no language, every pack does.
    pub(crate) fn loads_for(&self, language: Option<Language>) -> bool {
        other_language(self.language, language).is_none()
    }

    /// A register that is in effect for a document in `language` once chosen.
    fn register_for(&self, language: Option<Language>) -> bool {
        self.register && self.loads_for(language)
    }
}

/// The guidance of one chosen pack for the reader's audience.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChosenGuide {
    pub id: String,
    pub name: String,
    /// Its `guide`, then its audience guide, joined with a blank line.
    pub text: String,
}

pub struct Loaded {
    pub terms: TermList,
    pub greeting: Option<String>,
    pub farewell: Option<String>,
    /// The guidance texts for the audience, in load order: each pack's `guide`, then its
    /// `management_guide` or `engineer_guide`; the reader's last.
    pub guides: Vec<String>,
    pub reader: Option<ReaderLayer>,
    /// The reader's correction history (its pack's `history` file), if it has one.
    pub history: Option<String>,
    /// The reader's audience, or management with no reader.
    pub audience: Audience,
    /// The chosen packs that have guidance for the audience, in the order chosen.
    pub chosen: Vec<ChosenGuide>,
    /// The id of the register in effect: the chosen pack with `register = true`, if any and
    /// if it is not for the other language.
    pub register: Option<String>,
    /// The ids of the packs chosen by name that loaded, register included, in load order.
    pub chosen_ids: Vec<String>,
    /// Where each row came from, keyed by the lowercased term: the folder name of a default
    /// or project pack, the id of a pack chosen by name, `reader:<id>`, `project` for a project
    /// CSV, `--terms` for an extra list. The last list that contributed the term wins.
    pub origins: std::collections::HashMap<String, String>,
    /// The rows as they were before the personal rows went over them, when at least one
    /// personal row loaded; `None` when none did (`terms` are then those rows).
    pub main_terms: Option<TermList>,
    /// The language loaded for (`ListOptions.language`); `None` when every pack loaded.
    pub language: Option<Language>,
    pub warnings: Vec<String>,
    /// The warnings in `warnings` that are about the document rather than the lists: a pack the
    /// caller chose that is for the other language. The CLI names the input before them.
    pub document_warnings: Vec<String>,
    /// The config folder this load read: the packs copy, or the local folder. Readers are
    /// listed from it, so one call never reads two different sets of lists.
    pub config_dir: PathBuf,
}

impl Loaded {
    /// The list `term`'s row came from (ASCII case ignored), if it is in the loaded lists.
    pub fn origin(&self, term: &str) -> Option<&str> {
        self.origins
            .get(&term.to_ascii_lowercase())
            .map(String::as_str)
    }
}

/// A per-reader word layer found in `<config>/readers/<id>/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderLayer {
    pub id: String,
    /// The pack's `display_name`, or the id when there is none.
    pub name: String,
    /// The pack's `audience`; management when the key is missing.
    pub audience: Audience,
}

#[derive(Debug)]
pub struct ListError(pub String);

impl std::fmt::Display for ListError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ListError {}

/// The keys a `pack.toml` may set; any other key is warned about and ignored.
const PACK_KEYS: &[&str] = &[
    "name",
    "lists",
    "greeting",
    "farewell",
    "guide",
    "management_guide",
    "engineer_guide",
    "display_name",
    "audience",
    "history",
    "register",
    "language",
    "public",
];

#[derive(Deserialize)]
struct PackFile {
    #[serde(rename = "name")]
    _name: String,
    lists: Vec<String>,
    greeting: Option<String>,
    farewell: Option<String>,
    guide: Option<String>,
    management_guide: Option<String>,
    engineer_guide: Option<String>,
    display_name: Option<String>,
    audience: Option<String>,
    history: Option<String>,
    register: Option<bool>,
    /// `ko` or `en`: the documents the pack is for. Missing means both.
    language: Option<String>,
    /// `true` marks the pack as one a report may name by its id.
    public: Option<bool>,
}

#[derive(Deserialize)]
struct ConfigFile {
    default_packs: Vec<String>,
    #[serde(default)]
    named_packs: Vec<String>,
}

/// The keys `config.toml` may set.
const CONFIG_KEYS: &[&str] = &["default_packs", "named_packs"];

/// Which place a pack is loaded from; each allows different keys.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PackKind {
    Default,
    Reader,
    Named,
}

#[derive(Deserialize, Default)]
struct ProjectFile {
    default_packs: Option<bool>,
    #[serde(default)]
    packs: Vec<String>,
    #[serde(default)]
    terms: Vec<String>,
    /// Ids of packs chosen by name, loaded before the caller's.
    #[serde(default)]
    chosen_packs: Vec<String>,
    /// `ko` or `en`: the language of the folder's documents, when the caller names none.
    language: Option<String>,
}

/// The keys the project file may set.
const PROJECT_KEYS: &[&str] = &[
    "default_packs",
    "packs",
    "terms",
    "chosen_packs",
    "language",
];

/// What a project folder's `.silverplate.toml` chooses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectChoices {
    pub chosen_packs: Vec<String>,
    pub language: Option<Language>,
}

/// What `load_pack` did with a pack.
enum PackLoad {
    Loaded,
    /// The pack is for `pack` documents and this one is `document`, so nothing of it loaded.
    LeftOut {
        pack: Language,
        document: Language,
    },
}

#[derive(Default)]
struct Accum {
    audience: Audience,
    terms: TermList,
    greeting: Option<String>,
    farewell: Option<String>,
    guides: Vec<String>,
    history: Option<String>,
    /// Warnings from the packs' `pack.toml` files.
    warnings: Vec<String>,
    /// The list each term in `terms` came from, by lowercased term.
    origins: std::collections::HashMap<String, String>,
}

impl Accum {
    /// Overlays `later` onto the terms, recording `label` as the origin of each of its rows.
    fn overlay(&mut self, later: TermList, label: &str) {
        for row in later.iter() {
            self.origins
                .insert(row.term.to_ascii_lowercase(), label.to_string());
        }
        self.terms.overlay(later);
    }
}

fn read_text(path: &Path) -> Result<String, ListError> {
    let bytes = fs::read(path).map_err(|e| ListError(format!("{}: {e}", path.display())))?;
    String::from_utf8(bytes).map_err(|_| ListError(format!("{}: not UTF-8", path.display())))
}

/// Parse a TOML file into `T`, warning about keys not in `known`.
fn read_toml<T: serde::de::DeserializeOwned>(
    path: &Path,
    known: &[&str],
    warnings: Option<&mut Vec<String>>,
) -> Result<T, ListError> {
    let fail = |m: &dyn std::fmt::Display| ListError(format!("{}: {m}", path.display()));
    let table: toml::Table = read_text(path)?.parse().map_err(|e| fail(&e))?;
    if let Some(w) = warnings {
        for key in table.keys().filter(|k| !known.contains(&k.as_str())) {
            w.push(format!("{}: unknown key `{key}` ignored", path.display()));
        }
    }
    table.try_into().map_err(|e| fail(&e))
}

fn load_csv(path: &Path) -> Result<TermList, ListError> {
    let text = read_text(path)?;
    TermList::from_csv(&path.display().to_string(), &text).map_err(|e| ListError(e.to_string()))
}

/// One CSV field, quoted when it holds a comma, a quote or a line break, or when it starts with
/// `#`: a line whose text starts with `#` is a comment, but one starting with a quote is not.
pub(crate) fn csv_field(field: &str) -> String {
    let starts_with_hash = field
        .trim_start_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
        .starts_with('#');
    if starts_with_hash || field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

/// Reads a personal list. A row with no `regex` whose term is a row of `loaded` (the same
/// word whatever the ASCII case) takes that row's `regex` and `scope`, so a personal "use
/// this instead" or "keep this" row matches what the row it replaces matched.
pub(crate) fn personal_rows(
    name: &str,
    csv: &str,
    loaded: &TermList,
) -> Result<TermList, ListError> {
    let own = TermList::from_csv(name, csv).map_err(|e| ListError(e.to_string()))?;
    let mut text = String::from("term,regex,gloss,action,audience,source,scope\n");
    for row in own.iter() {
        let inherited = if row.regex.is_empty() {
            let key = row.term.to_ascii_lowercase();
            loaded
                .iter()
                .rev()
                .find(|t| t.term.to_ascii_lowercase() == key)
        } else {
            None
        };
        let (regex, scope) = match inherited {
            Some(t) => (t.regex.as_str(), t.scope),
            None => (row.regex.as_str(), row.scope),
        };
        let action = match row.action {
            Action::Explain => "explain",
            Action::Replace => "replace",
            Action::Keep => "keep",
        };
        let scope = match scope {
            Scope::Raw => "raw",
            Scope::Prose => "",
        };
        let fields = [
            row.term.as_str(),
            regex,
            row.gloss.as_str(),
            action,
            row.audience.map_or("", Audience::as_str),
            row.source.as_str(),
            scope,
        ];
        let line: Vec<String> = fields.iter().map(|f| csv_field(f)).collect();
        text.push_str(&line.join(","));
        text.push('\n');
    }
    TermList::from_csv(name, &text).map_err(|e| ListError(e.to_string()))
}

/// The personal list at `path`, cut to the audience; a missing file is no rows. Before the
/// first personal row goes over the terms, `main_terms` keeps a copy of them. `label` is
/// the origin its rows are recorded under.
fn load_personal(
    path: &Path,
    acc: &mut Accum,
    main_terms: &mut Option<TermList>,
    label: &str,
) -> Result<(), ListError> {
    if !path.is_file() {
        return Ok(());
    }
    let rows = personal_rows(&path.display().to_string(), &read_text(path)?, &acc.terms)?
        .for_audience(acc.audience);
    if !rows.is_empty() && main_terms.is_none() {
        *main_terms = Some(acc.terms.clone());
    }
    acc.overlay(rows, label);
    Ok(())
}

/// A reader pack's `audience`: management when the key is missing.
fn parse_audience(path: &Path, value: Option<&str>) -> Result<Audience, ListError> {
    match value {
        None => Ok(Audience::Management),
        Some(v) => Audience::from_name(v).ok_or_else(|| {
            ListError(format!(
                "{}: audience must be management or engineer",
                path.display()
            ))
        }),
    }
}

/// A `language` value of `path` (a `pack.toml` or the project file): `None` when missing.
fn parse_language(path: &Path, value: Option<&str>) -> Result<Option<Language>, ListError> {
    value
        .map(|v| {
            Language::from_code(v)
                .ok_or_else(|| ListError(format!("{}: language must be ko or en", path.display())))
        })
        .transpose()
}

/// `dir`'s project file and its path; `None` when there is none.
fn read_project(
    dir: &Path,
    warnings: Option<&mut Vec<String>>,
) -> Result<Option<(PathBuf, ProjectFile)>, ListError> {
    let path = dir.join(".silverplate.toml");
    if !path.is_file() {
        return Ok(None);
    }
    let project = read_toml(&path, PROJECT_KEYS, warnings)?;
    Ok(Some((path, project)))
}

/// What `project_dir`'s `.silverplate.toml` chooses; the default when there is no such file.
pub fn project_choices(project_dir: &Path) -> Result<ProjectChoices, ListError> {
    let Some((path, project)) = read_project(project_dir, None)? else {
        return Ok(ProjectChoices::default());
    };
    Ok(ProjectChoices {
        language: parse_language(&path, project.language.as_deref())?,
        chosen_packs: project.chosen_packs,
    })
}

/// Why `resolve_language` failed.
#[derive(Debug, PartialEq, Eq)]
pub enum LanguageError {
    /// The project file is broken; the message names it.
    Project(String),
    /// The text cannot be read in its format.
    Text(String),
}

impl LanguageError {
    /// The message, the input's `name` before an error in the text. A broken project file is
    /// about the folder, not the input, so its message stands alone.
    pub fn named(&self, name: &str) -> String {
        match self {
            LanguageError::Project(message) => message.clone(),
            LanguageError::Text(message) => format!("{name}: {message}"),
        }
    }
}

impl std::fmt::Display for LanguageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LanguageError::Project(message) | LanguageError::Text(message) => f.write_str(message),
        }
    }
}

/// The language to check `text` in: `given` by the caller, else the one `project_dir`'s
/// project file names, else the one the text is written in.
pub fn resolve_language(
    given: Option<Language>,
    project_dir: Option<&Path>,
    text: &str,
    format: Format,
) -> Result<Language, LanguageError> {
    if let Some(language) = given {
        return Ok(language);
    }
    if let Some(dir) = project_dir {
        let choices = project_choices(dir).map_err(|e| LanguageError::Project(e.0))?;
        if let Some(language) = choices.language {
            return Ok(language);
        }
    }
    detect_language(text, format).map_err(|e| LanguageError::Text(e.to_string()))
}

/// The language of the writing guide: `given` by the caller, else the one `project_dir`'s
/// project file names, else Korean.
pub fn guide_language(
    given: Option<Language>,
    project_dir: Option<&Path>,
) -> Result<Language, ListError> {
    if let Some(language) = given {
        return Ok(language);
    }
    let folder = match project_dir {
        Some(dir) => project_choices(dir)?.language,
        None => None,
    };
    Ok(folder.unwrap_or(Language::Korean))
}

/// The last component of a pack's folder, its label as the origin of its rows.
fn folder_name(dir: &Path) -> String {
    dir.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// Loads one pack into `acc`, each list cut to the audience first. `audience` and `history`
/// in `pack.toml` are only for a reader's pack, and `register` only for a pack chosen by
/// name, whose greeting and farewell are not read. A pack whose `language` is not
/// `language` loads nothing (no rows, guide, history, greeting or farewell) and says so;
/// its `pack.toml` is checked all the same. With no `language` every pack loads.
fn load_pack(
    dir: &Path,
    acc: &mut Accum,
    kind: PackKind,
    language: Option<Language>,
    label: &str,
) -> Result<PackLoad, ListError> {
    if !dir.is_dir() {
        return Err(ListError(format!(
            "{}: pack folder not found",
            dir.display()
        )));
    }
    let path = dir.join("pack.toml");
    let mut pack: PackFile = read_toml(&path, PACK_KEYS, Some(&mut acc.warnings))?;
    let is_reader = kind == PackKind::Reader;
    if kind == PackKind::Named {
        let greeting = pack.greeting.take();
        let farewell = pack.farewell.take();
        if greeting.is_some() || farewell.is_some() {
            acc.warnings.push(format!(
                "{}: greeting and farewell are not read in a pack chosen by name",
                path.display()
            ));
        }
    }
    if !is_reader && pack.audience.is_some() {
        return Err(ListError(format!(
            "{}: audience is read only in a reader's pack.toml",
            path.display()
        )));
    }
    if !is_reader && pack.history.is_some() {
        return Err(ListError(format!(
            "{}: history is read only in a reader's pack.toml",
            path.display()
        )));
    }
    if kind != PackKind::Named && pack.register.is_some() {
        return Err(ListError(format!(
            "{}: register is read only in a pack chosen by name",
            path.display()
        )));
    }
    let written_for = parse_language(&path, pack.language.as_deref())?;
    if let Some((pack, document)) = other_language(written_for, language) {
        return Ok(PackLoad::LeftOut { pack, document });
    }
    let mut count = 0;
    for list in &pack.lists {
        let terms = load_csv(&join_rel(dir, list))?;
        count += terms.len();
        let terms = terms.for_audience(acc.audience);
        acc.overlay(terms, label);
    }
    let has_guide =
        pack.guide.is_some() || pack.management_guide.is_some() || pack.engineer_guide.is_some();
    // A pack that names lists must load a row from them, guide or not: an empty or
    // damaged list must not pass silently. Only `lists = []` makes a guide-only pack.
    if count == 0 && !pack.lists.is_empty() {
        return Err(ListError(format!("{}: pack loads no terms", dir.display())));
    }
    if count == 0 && !has_guide {
        return Err(ListError(format!(
            "{}: pack loads no terms and no guide",
            dir.display()
        )));
    }
    if acc.greeting.is_none() {
        acc.greeting = pack.greeting;
    }
    if acc.farewell.is_none() {
        acc.farewell = pack.farewell;
    }
    // Every declared guide is read, so a broken file is an error for every audience.
    let read_guide = |name: &Option<String>| -> Result<Option<String>, ListError> {
        name.as_ref().map(|n| read_text(&join_rel(dir, n))).transpose()
    };
    let general = read_guide(&pack.guide)?;
    let management = read_guide(&pack.management_guide)?;
    let engineer = read_guide(&pack.engineer_guide)?;
    let for_audience = match acc.audience {
        Audience::Management => management,
        Audience::Engineer => engineer,
    };
    acc.guides.extend(general.into_iter().chain(for_audience));
    if let Some(history) = read_guide(&pack.history)? {
        if history.trim().is_empty() {
            // A blank file would print a "Correction history" heading with nothing under it.
            let file = join_rel(dir, pack.history.as_deref().unwrap_or_default());
            acc.warnings
                .push(format!("{}: the history file is empty", file.display()));
        } else {
            acc.history = Some(history);
        }
    }
    Ok(PackLoad::Loaded)
}

/// A reader id or a pack id is `^[a-z0-9][a-z0-9_-]*$`; anything else never reaches the
/// filesystem.
pub(crate) fn valid_pack_id(id: &str) -> bool {
    let mut chars = id.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// The layer of one reader folder, read from its `pack.toml`.
fn reader_layer(dir: &Path, id: String) -> Result<ReaderLayer, ListError> {
    let path = dir.join("pack.toml");
    let pack: PackFile = read_toml(&path, &[], None)?;
    let audience = parse_audience(&path, pack.audience.as_deref())?;
    let name = pack.display_name.unwrap_or_else(|| id.clone());
    Ok(ReaderLayer { id, name, audience })
}

/// Every folder in `<config_dir>/readers/` with a valid id and a `pack.toml`, sorted by id.
pub fn readers(config_dir: &Path) -> Result<Vec<ReaderLayer>, ListError> {
    let root = config_dir.join("readers");
    if !root.is_dir() {
        return Ok(vec![]);
    }
    let entries = fs::read_dir(&root).map_err(|e| ListError(format!("{}: {e}", root.display())))?;
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| ListError(format!("{}: {e}", root.display())))?;
        let dir = entry.path();
        let Some(id) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !valid_pack_id(&id) || !dir.is_dir() || !dir.join("pack.toml").is_file() {
            continue;
        }
        found.push(reader_layer(&dir, id)?);
    }
    found.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(found)
}

/// The ids of `named` checked against `config.toml`'s rules (`config` is its path): each
/// ends in a valid id, no id twice, no path also in `default_packs`. Returns (id, path).
fn named_entries(
    config: &Path,
    default_packs: &[String],
    named: &[String],
) -> Result<Vec<(String, String)>, ListError> {
    let mut out: Vec<(String, String)> = Vec::new();
    for value in named {
        let id = Path::new(value)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|id| valid_pack_id(id))
            .ok_or_else(|| {
                ListError(format!(
                    "{}: named_packs entry `{value}` must end in an id of lowercase letters, \
                     digits, `-` or `_`",
                    config.display()
                ))
            })?;
        if out.iter().any(|(seen, _)| seen == id) {
            return Err(ListError(format!(
                "{}: two named_packs entries have the id `{id}`",
                config.display()
            )));
        }
        if default_packs.contains(value) {
            return Err(ListError(format!(
                "{}: `{value}` is in both default_packs and named_packs",
                config.display()
            )));
        }
        out.push((id.to_string(), value.clone()));
    }
    Ok(out)
}

/// The packs chosen by name that `config_dir/config.toml` lists, in its order; empty when
/// the file or the key is missing. Each pack's `pack.toml` is read for its `display_name`,
/// `register` and `language`; one that cannot be read is listed by its id, as no register
/// and for both languages, and loading that pack reports the problem, so one broken pack
/// never stops the guidance of the others (`verify_config` finds it). So is a `language`
/// that is not `ko` or `en`.
pub fn named_packs(config_dir: &Path) -> Result<Vec<NamedPack>, ListError> {
    let path = config_dir.join("config.toml");
    if !path.is_file() {
        return Ok(vec![]);
    }
    let config: ConfigFile = read_toml(&path, CONFIG_KEYS, None)?;
    Ok(
        named_entries(&path, &config.default_packs, &config.named_packs)?
            .into_iter()
            .map(|(id, value)| {
                let dir = join_rel(config_dir, &value);
                let (name, register, language) =
                    match read_toml::<PackFile>(&dir.join("pack.toml"), &[], None) {
                        Ok(pack) => (
                            pack.display_name.unwrap_or_else(|| id.clone()),
                            pack.register.unwrap_or(false),
                            pack.language.as_deref().and_then(Language::from_code),
                        ),
                        Err(_) => (id.clone(), false, None),
                    };
                NamedPack {
                    id,
                    name,
                    dir,
                    register,
                    language,
                }
            })
            .collect(),
    )
}

/// The folder names of the default packs that `config_dir/config.toml` lists, in its order
/// (`packs/base` → `base`); empty when the file is missing.
pub fn default_pack_ids(config_dir: &Path) -> Result<Vec<String>, ListError> {
    let path = config_dir.join("config.toml");
    if !path.is_file() {
        return Ok(vec![]);
    }
    let config: ConfigFile = read_toml(&path, CONFIG_KEYS, None)?;
    Ok(config
        .default_packs
        .iter()
        .filter_map(|value| {
            Path::new(value)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .collect())
}

/// A pack of `config.toml` whose `pack.toml` says `public = true`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PublicPack {
    /// The last part of its path.
    pub id: String,
    /// In `default_packs` (else in `named_packs`).
    pub default: bool,
    pub dir: PathBuf,
    /// The `lists` of its `pack.toml`, verbatim: file names relative to `dir`.
    pub lists: Vec<String>,
}

/// The packs in `config_dir/config.toml`'s `default_packs` and `named_packs` whose `pack.toml`
/// has `public = true`, in config order, at the folders the loader reads. A pack whose
/// `pack.toml` cannot be read is not public; a config that cannot be read has none. A repeated
/// id keeps its first place.
pub(crate) fn public_packs(config_dir: &Path) -> Vec<PublicPack> {
    let path = config_dir.join("config.toml");
    let Ok(config) = read_toml::<ConfigFile>(&path, CONFIG_KEYS, None) else {
        return vec![];
    };
    let defaults = config.default_packs.len();
    let mut found: Vec<PublicPack> = Vec::new();
    for (i, value) in config
        .default_packs
        .iter()
        .chain(config.named_packs.iter())
        .enumerate()
    {
        let dir = join_rel(config_dir, value);
        let Ok(pack) = read_toml::<PackFile>(&dir.join("pack.toml"), &[], None) else {
            continue;
        };
        let id = folder_name(&dir);
        if pack.public == Some(true) && !found.iter().any(|p| p.id == id) {
            found.push(PublicPack {
                id,
                default: i < defaults,
                dir,
                lists: pack.lists,
            });
        }
    }
    found
}

/// The default pack folder names and the named pack ids of a lists folder, in that order.
pub fn pack_ids(config_dir: &Path) -> Result<Vec<String>, ListError> {
    let mut ids = default_pack_ids(config_dir)?;
    ids.extend(named_packs(config_dir)?.into_iter().map(|p| p.id));
    Ok(ids)
}

/// The file of a pack of the user's own that holds its rows.
pub(crate) const OWN_PACK_ROWS: &str = "terms.csv";

/// A pack of the user's own: a folder of the user's rows that is in effect only when it is
/// named, like a pack chosen by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnPack {
    pub id: String,
    pub name: String,
    pub dir: PathBuf,
}

/// Every folder in `dir` with a valid id and a `pack.toml`, sorted by id; `name` is its
/// `display_name`, else the id. A missing `dir` is no packs. A `pack.toml` that cannot be
/// read is listed by its id, and loading that pack reports the problem, so one broken pack
/// never hides the others.
pub fn own_packs(dir: &Path) -> Result<Vec<OwnPack>, ListError> {
    if !dir.is_dir() {
        return Ok(vec![]);
    }
    let entries = fs::read_dir(dir).map_err(|e| ListError(format!("{}: {e}", dir.display())))?;
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| ListError(format!("{}: {e}", dir.display())))?;
        let pack_dir = entry.path();
        let Some(id) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !valid_pack_id(&id) || !pack_dir.is_dir() || !pack_dir.join("pack.toml").is_file() {
            continue;
        }
        let name = read_toml::<PackFile>(&pack_dir.join("pack.toml"), &[], None)
            .ok()
            .and_then(|pack| pack.display_name)
            .unwrap_or_else(|| id.clone());
        found.push(OwnPack {
            id,
            name,
            dir: pack_dir,
        });
    }
    found.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(found)
}

/// `own` are the ids of the user's own packs; they are named only when there are some.
fn unknown_pack(id: &str, known: &[NamedPack], config_dir: &Path, own: &[String]) -> ListError {
    let mut message = if known.is_empty() {
        format!(
            "unknown pack `{id}`; no packs chosen by name in {}",
            config_dir.join("config.toml").display()
        )
    } else {
        let ids: Vec<&str> = known.iter().map(|p| p.id.as_str()).collect();
        format!(
            "unknown pack `{id}`; packs chosen by name: {}",
            ids.join(", ")
        )
    };
    if !own.is_empty() {
        message.push_str(&format!("; your own packs: {}", own.join(", ")));
    }
    ListError(message)
}

/// `ids` found in `known`, in order, without repeats; at most one of them a register for a
/// document in `language`, so one register for each language may be chosen (with no
/// language, every register counts). `file` is the project file that chose them, which
/// prefixes an error; `None` for the caller. `own` are the ids of the user's own packs,
/// which the error for an unknown id names.
fn resolve_chosen(
    ids: &[String],
    known: &[NamedPack],
    config_dir: &Path,
    file: Option<&Path>,
    language: Option<Language>,
    own: &[String],
) -> Result<Vec<NamedPack>, ListError> {
    let fail = |e: ListError| match file {
        Some(f) => ListError(format!("{}: {}", f.display(), e.0)),
        None => e,
    };
    let mut out: Vec<NamedPack> = Vec::new();
    for id in ids {
        let pack = known
            .iter()
            .find(|p| &p.id == id)
            .ok_or_else(|| fail(unknown_pack(id, known, config_dir, own)))?;
        if out.iter().any(|p| p.id == pack.id) {
            continue;
        }
        if let Some(first) = out
            .iter()
            .find(|p| pack.register_for(language) && p.register_for(language))
        {
            return Err(fail(ListError(format!(
                "registers `{}` and `{}` are both chosen; choose one",
                first.id, pack.id
            ))));
        }
        out.push(pack.clone());
    }
    Ok(out)
}

fn find_reader(config_dir: &Path, id: &str) -> Result<ReaderLayer, ListError> {
    let known = if valid_pack_id(id) {
        let all = readers(config_dir)?;
        if let Some(found) = all.iter().find(|r| r.id == id) {
            return Ok(found.clone());
        }
        all
    } else {
        readers(config_dir)?
    };
    Err(ListError(if known.is_empty() {
        format!(
            "unknown reader `{id}`; no readers in {}",
            config_dir.join("readers").display()
        )
    } else {
        let ids: Vec<&str> = known.iter().map(|r| r.id.as_str()).collect();
        format!("unknown reader `{id}`; known readers: {}", ids.join(", "))
    }))
}

pub fn load(opts: &ListOptions) -> Result<Loaded, ListError> {
    let layer = match &opts.reader {
        Some(id) => Some(find_reader(&opts.config_dir, id)?),
        None => None,
    };
    load_layer(opts, layer)
}

/// `load` with the reader already resolved (`opts.reader` is ignored).
fn load_layer(opts: &ListOptions, reader: Option<ReaderLayer>) -> Result<Loaded, ListError> {
    let mut warnings = Vec::new();
    let mut project_warnings = Vec::new();
    let mut acc = Accum::default();

    // The reader comes first: its audience decides which rows every other list contributes.
    if let Some(layer) = &reader {
        acc.audience = layer.audience;
    }

    let found = match &opts.project_dir {
        Some(dir) => read_project(dir, Some(&mut project_warnings))?,
        None => None,
    };
    // The folder's language is only checked here: the caller has applied it already
    // (`resolve_language`, `guide_language`), as `opts.language`.
    if let Some((path, project)) = &found {
        parse_language(path, project.language.as_deref())?;
    }
    let (project_file, project) = found.unzip();
    let project_default = project.as_ref().and_then(|p| p.default_packs);

    // Chosen packs are resolved before anything loads; `load` has found the reader already,
    // so an unknown reader is reported before an unknown pack. The folder's come first, then
    // the caller's. Only registers for the document's language count, so a folder holding
    // both languages may choose one of each; a register the caller chose replaces the
    // folder's for that language.
    //
    // An id the caller chose is looked for among the user's own packs first; one found there
    // is an own pack, whatever the word lists hold under that id. The folder's file names
    // packs of the word lists only.
    let folder_ids = project.as_ref().map_or(&[][..], |p| p.chosen_packs.as_slice());
    let mut own_chosen: Vec<OwnPack> = Vec::new();
    let mut own_warnings = Vec::new();
    let chosen_packs: Vec<NamedPack> = if opts.packs.is_empty() && folder_ids.is_empty() {
        Vec::new()
    } else {
        let known = named_packs(&opts.config_dir)?;
        let own = match (&opts.personal_dir, opts.packs.is_empty()) {
            (Some(dir), false) => own_packs(&dir.join("packs"))?,
            _ => Vec::new(),
        };
        let own_ids: Vec<String> = own.iter().map(|p| p.id.clone()).collect();
        let mut free_ids: Vec<String> = Vec::new();
        for id in &opts.packs {
            match own.iter().find(|p| &p.id == id) {
                Some(pack) if own_chosen.contains(pack) => {}
                Some(pack) => {
                    if known.iter().any(|p| p.id == pack.id) {
                        own_warnings.push(format!(
                            "pack `{id}` is both one of your own packs and a pack in the word \
                             lists; your own pack was used"
                        ));
                    }
                    own_chosen.push(pack.clone());
                }
                None => free_ids.push(id.clone()),
            }
        }
        let folder = resolve_chosen(
            folder_ids,
            &known,
            &opts.config_dir,
            project_file.as_deref(),
            opts.language,
            &[],
        )?;
        let caller = resolve_chosen(
            &free_ids,
            &known,
            &opts.config_dir,
            None,
            opts.language,
            &own_ids,
        )?;
        let caller_register = caller.iter().any(|p| p.register_for(opts.language));
        let mut all: Vec<NamedPack> = Vec::new();
        for pack in folder
            .into_iter()
            .filter(|p| !(caller_register && p.register_for(opts.language)))
            .chain(caller)
        {
            if !all.iter().any(|p| p.id == pack.id) {
                all.push(pack);
            }
        }
        all
    };

    if opts.default_packs && project_default != Some(false) {
        let path = opts.config_dir.join("config.toml");
        if !path.is_file() {
            return Err(ListError(format!(
                "{}: cannot read the config file; create it or pass --no-default-terms",
                path.display()
            )));
        }
        let config: ConfigFile = read_toml(&path, CONFIG_KEYS, Some(&mut warnings))?;
        named_entries(&path, &config.default_packs, &config.named_packs)?;
        if config.default_packs.is_empty() {
            warnings.push(format!(
                "{}: default_packs is empty; no default word lists are loaded",
                path.display()
            ));
        }
        for pack in &config.default_packs {
            let dir = join_rel(&opts.config_dir, pack);
            let label = folder_name(&dir);
            load_pack(&dir, &mut acc, PackKind::Default, opts.language, &label)?;
        }
    }

    warnings.append(&mut project_warnings);

    if let (Some(project), Some(dir)) = (&project, &opts.project_dir) {
        for pack in &project.packs {
            let pack_dir = join_rel(dir, pack);
            let label = folder_name(&pack_dir);
            load_pack(
                &pack_dir,
                &mut acc,
                PackKind::Default,
                opts.language,
                &label,
            )?;
        }
        for list in &project.terms {
            let terms = load_csv(&join_rel(dir, list))?.for_audience(acc.audience);
            acc.overlay(terms, "project");
        }
    }
    if let Some(dir) = &opts.project_dir {
        let path = dir.join(".jargon-terms.csv");
        if path.is_file() {
            let terms = load_csv(&path)?.for_audience(acc.audience);
            acc.overlay(terms, "project");
        }
    }
    for path in &opts.extra_terms {
        let terms = load_csv(path)?.for_audience(acc.audience);
        acc.overlay(terms, "--terms");
    }

    // A reader for the other language keeps its audience (set above) and its identity; only
    // its rows, guides and history stay out.
    if let Some(layer) = &reader {
        load_pack(
            &opts.config_dir.join("readers").join(&layer.id),
            &mut acc,
            PackKind::Reader,
            opts.language,
            &format!("reader:{}", layer.id),
        )?;
    }

    // Each chosen pack loads on its own, so its texts stay out of the default guidance. Its
    // rows go over every other list's, the reader's included; the register's go last, so the
    // document's register wins for a shared word. The guides keep the order chosen.
    let mut chosen = Vec::new();
    let mut register = None;
    let mut register_terms = None;
    let mut chosen_ids = Vec::new();
    let mut document_warnings = Vec::new();
    for pack in &chosen_packs {
        let mut one = Accum {
            audience: acc.audience,
            ..Accum::default()
        };
        let load = load_pack(
            &pack.dir,
            &mut one,
            PackKind::Named,
            opts.language,
            &pack.id,
        )?;
        acc.warnings.append(&mut one.warnings);
        if let PackLoad::LeftOut {
            pack: written_for,
            document,
        } = load
        {
            // Nothing of it is used; a register so left out is not in effect. Only a pack the
            // caller chose is reported: a folder may hold documents in both languages, so a
            // pack it chose may serve only some of them.
            if opts.packs.contains(&pack.id) {
                let warning = format!(
                    "pack `{}` is for {} documents and this document is {}; its rows and \
                     guidance were not used",
                    pack.id,
                    written_for.name(),
                    document.name()
                );
                document_warnings.push(warning.clone());
                acc.warnings.push(warning);
            }
            continue;
        }
        // Its rows are already cut to the audience, so none left means none for this reader.
        let has_rows = !one.terms.is_empty();
        chosen_ids.push(pack.id.clone());
        if pack.register {
            register = Some(pack.id.clone());
            register_terms = Some((one.terms, one.origins));
        } else {
            acc.terms.overlay(one.terms);
            acc.origins.extend(one.origins);
        }
        // A blank file adds nothing, so it counts as no guidance.
        let parts: Vec<&str> = one
            .guides
            .iter()
            .map(String::as_str)
            .filter(|g| !g.trim().is_empty())
            .collect();
        if !parts.is_empty() {
            chosen.push(ChosenGuide {
                id: pack.id.clone(),
                name: pack.name.clone(),
                text: parts.join("\n\n"),
            });
        } else if !has_rows {
            // A pack that loaded rows did something; only one with neither is a mistake.
            acc.warnings.push(format!(
                "pack `{}` has no guidance for {} readers",
                pack.id,
                acc.audience.as_str()
            ));
        }
    }
    if let Some((terms, origins)) = register_terms {
        acc.terms.overlay(terms);
        acc.origins.extend(origins);
    }
    // The user's own rows go last of all, over the register's too, so what the user decided wins.
    let mut main_terms = None;
    if opts.default_packs && project_default != Some(false) {
        if let Some(dir) = &opts.personal_dir {
            load_personal(&dir.join("terms.csv"), &mut acc, &mut main_terms, "personal")?;
            if let Some(layer) = &reader {
                let path = dir.join("readers").join(format!("{}.csv", layer.id));
                load_personal(&path, &mut acc, &mut main_terms, "personal")?;
            }
        }
    }
    // The user's own packs that the caller named go over those, in the order named, with or
    // without the default packs: they are the user's rows too, and they serve a document in
    // either language.
    for pack in &own_chosen {
        // A pack of the user's own keeps its rows in the one file the row tools write. A
        // `pack.toml` made by hand that names another is told so, not followed: the tools
        // would count and change a file the checks do not read.
        let file: PackFile = read_toml(&pack.dir.join("pack.toml"), &[], None)?;
        for list in file.lists.iter().filter(|l| l.as_str() != OWN_PACK_ROWS) {
            acc.warnings.push(format!(
                "your pack `{}` names `{list}` in its pack.toml; a pack of your own keeps its \
                 rows in {OWN_PACK_ROWS}, so that file was not read",
                pack.id
            ));
        }
        let rows = pack.dir.join(OWN_PACK_ROWS);
        load_personal(&rows, &mut acc, &mut main_terms, "personal")?;
        chosen_ids.push(pack.id.clone());
    }
    acc.warnings.append(&mut own_warnings);
    warnings.append(&mut acc.warnings);

    Ok(Loaded {
        terms: acc.terms,
        greeting: acc.greeting,
        farewell: acc.farewell,
        guides: acc.guides,
        reader,
        history: acc.history,
        audience: acc.audience,
        chosen,
        register,
        chosen_ids,
        origins: acc.origins,
        main_terms,
        language: opts.language,
        warnings,
        document_warnings,
        config_dir: opts.config_dir.clone(),
    })
}

/// The keys of a `pack.toml` that name a file in the pack's folder.
const PACK_PATH_KEYS: &[&str] = &[
    "lists",
    "guide",
    "management_guide",
    "engineer_guide",
    "history",
];

/// `fs::canonicalize`, but on Windows without the `\\?\` prefix it puts before a drive
/// letter, so a path in a message reads as the user would write it.
pub(crate) fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    let full = fs::canonicalize(path)?;
    if cfg!(windows) {
        if let Some(rest) = full.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
            if rest.as_bytes().get(1) == Some(&b':') {
                return Ok(PathBuf::from(rest));
            }
        }
    }
    Ok(full)
}

/// Whether `e`, from a `try_lock_*` call, means another holder has the lock. Unix says
/// `WouldBlock`; Windows says "lock violation" (os error 33), which is not `WouldBlock`.
pub(crate) fn lock_is_busy(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::WouldBlock
        || e.raw_os_error() == fs2::lock_contended_error().raw_os_error()
}

/// `base` joined with `rel`, a path as a list file writes it: each `/`-separated part is
/// joined on its own, so a printed path has one kind of separator on Windows too. An
/// absolute `rel` is joined as given, as `Path::join` does.
pub(crate) fn join_rel(base: &Path, rel: &str) -> PathBuf {
    if Path::new(rel).is_absolute() {
        return base.join(rel);
    }
    rel.split('/')
        .filter(|part| !part.is_empty())
        .fold(base.to_path_buf(), |path, part| path.join(part))
}

/// A path named in a config folder stays in it: every part a plain name, so not
/// absolute (a root or a drive is not a plain name), no `.` and no `..`.
fn stays_in_folder(value: &str) -> bool {
    Path::new(value)
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// The string values of `key`: one string, or the strings of an array.
fn string_values<'a>(table: &'a toml::Table, key: &str) -> Vec<&'a str> {
    match table.get(key) {
        Some(toml::Value::String(s)) => vec![s.as_str()],
        Some(toml::Value::Array(items)) => items.iter().filter_map(toml::Value::as_str).collect(),
        _ => vec![],
    }
}

/// Every path in `config_dir` that would be read from outside it: a `default_packs` entry
/// of `config.toml`, or a file named in the `pack.toml` of a default pack or of a reader in
/// `reader_ids`. A file that does not parse is skipped here; loading it reports it.
fn paths_outside(config_dir: &Path, reader_ids: &[String]) -> Vec<String> {
    let table = |path: &Path| read_text(path).ok()?.parse::<toml::Table>().ok();
    let outside = |file: &Path, key: &str, value: &str| {
        format!(
            "{}: `{key}` must be a relative path inside the folder, with no `.` or `..` \
             (got `{value}`)",
            file.display()
        )
    };
    let mut problems = Vec::new();
    let mut pack_dirs = Vec::new();
    let config = config_dir.join("config.toml");
    if let Some(t) = table(&config) {
        for key in ["default_packs", "named_packs"] {
            for value in string_values(&t, key) {
                if stays_in_folder(value) {
                    pack_dirs.push(join_rel(config_dir, value));
                } else {
                    problems.push(outside(&config, key, value));
                }
            }
        }
    }
    pack_dirs.extend(
        reader_ids
            .iter()
            .map(|id| config_dir.join("readers").join(id)),
    );
    for dir in pack_dirs {
        let path = dir.join("pack.toml");
        let Some(t) = table(&path) else { continue };
        for key in PACK_PATH_KEYS {
            for value in string_values(&t, key) {
                if !stays_in_folder(value) {
                    problems.push(outside(&path, key, value));
                }
            }
        }
    }
    problems
}

/// Every problem in a config folder (a packs snapshot or the local one), empty when it is sound.
/// First every path the folder names is checked to stay inside it: a packs copy arrives over
/// the network, so it may not read other files into a prompt. If one leaves, those paths are
/// the problems and nothing is loaded, so no file outside the folder is opened. Otherwise
/// loads the default packs with no reader (management), then once per reader folder, so a
/// broken reader, a missing guide or an unknown audience is found. Warnings are not problems.
pub fn verify_config(config_dir: &Path) -> Vec<String> {
    let mut problems: Vec<String> = Vec::new();
    let mut add = |text: String| {
        if !problems.contains(&text) {
            problems.push(text);
        }
    };
    // Take each reader folder on its own, so one broken reader cannot hide the others.
    let mut ids: Vec<String> = fs::read_dir(config_dir.join("readers"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().join("pack.toml").is_file())
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .filter(|id| valid_pack_id(id))
        .collect();
    ids.sort();
    let outside = paths_outside(config_dir, &ids);
    if !outside.is_empty() {
        outside.into_iter().for_each(add);
        return problems;
    }
    let options = ListOptions {
        config_dir: config_dir.to_path_buf(),
        project_dir: None,
        default_packs: true,
        extra_terms: vec![],
        reader: None,
        packs: vec![],
        language: None,
        personal_dir: None,
    };
    if let Err(e) = load_layer(&options, None) {
        add(e.0);
    }
    // Each pack chosen by name once, with no reader: every declared guide file is read
    // whatever the audience, so one load finds a broken one.
    match named_packs(config_dir) {
        Err(e) => add(e.0),
        Ok(named) => {
            for pack in named {
                let chosen = ListOptions {
                    config_dir: config_dir.to_path_buf(),
                    project_dir: None,
                    default_packs: true,
                    extra_terms: vec![],
                    reader: None,
                    packs: vec![pack.id],
                    language: None,
                    personal_dir: None,
                };
                if let Err(e) = load_layer(&chosen, None) {
                    add(e.0);
                }
            }
        }
    }
    for id in ids {
        let dir = config_dir.join("readers").join(&id);
        match reader_layer(&dir, id).and_then(|layer| load_layer(&options, Some(layer))) {
            Ok(_) => {}
            Err(e) => add(e.0),
        }
    }
    problems
}

/// The home folder: `HOME`, or on Windows (which sets no `HOME`) `USERPROFILE`. An empty value
/// counts as unset; with neither, an empty path, as before.
pub fn user_home() -> PathBuf {
    let profile = if cfg!(windows) { std::env::var_os("USERPROFILE") } else { None };
    home_of(std::env::var_os("HOME"), profile)
}

fn home_of(home: Option<std::ffi::OsString>, profile: Option<std::ffi::OsString>) -> PathBuf {
    [home, profile]
        .into_iter()
        .flatten()
        .find(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_default()
}

pub fn config_dir_from(xdg_config_home: Option<&str>, home: &Path) -> PathBuf {
    match xdg_config_home {
        Some(x) if !x.is_empty() => Path::new(x).join("silverplate"),
        _ => home.join(".config").join("silverplate"),
    }
}

pub fn find_project_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|d| d.join(".silverplate.toml").is_file() || d.join(".jargon-terms.csv").is_file())
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use silverplate_core::Audience;
    use std::fs;
    use tempfile::TempDir;

    /// `rel`, written with `/`, as this system prints a path: `\\` between parts on Windows.
    fn native(rel: &str) -> String {
        rel.replace('/', std::path::MAIN_SEPARATOR_STR)
    }

    const DEMO_CSV: &str = "term,regex,gloss,action\n플릿,,전장비,replace\n커밋,,,explain\n";

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// A temp dir holding `cfg/` with a `demo` pack; returns (tmp, config_dir).
    fn demo_config() -> (TempDir, PathBuf) {
        let tmp = TempDir::new().unwrap();
        let cfg = tmp.path().join("cfg");
        write(
            &cfg.join("config.toml"),
            "default_packs = [\"packs/demo\"]\n",
        );
        write(
            &join_rel(&cfg, "packs/demo/pack.toml"),
            "name = \"demo\"\nlists = [\"terms.csv\"]\ngreeting = \"hello!\"\nfarewell = \"bye!\"\n",
        );
        write(&join_rel(&cfg, "packs/demo/terms.csv"), DEMO_CSV);
        (tmp, cfg)
    }

    fn opts(config_dir: &Path) -> ListOptions {
        ListOptions {
            config_dir: config_dir.to_path_buf(),
            project_dir: None,
            default_packs: true,
            extra_terms: vec![],
            reader: None,
            packs: vec![],
            language: None,
            personal_dir: None,
        }
    }

    /// Writes `cfg/readers/<id>/` with the given pack.toml text and one `terms.csv`.
    fn reader(cfg: &Path, id: &str, pack_toml: &str, csv: &str) {
        write(&cfg.join("readers").join(id).join("pack.toml"), pack_toml);
        write(&cfg.join("readers").join(id).join("terms.csv"), csv);
    }

    fn names(l: &Loaded) -> Vec<String> {
        l.terms.iter().map(|t| t.term.clone()).collect()
    }

    fn err(r: Result<Loaded, ListError>) -> String {
        match r {
            Err(e) => e.0,
            Ok(_) => panic!("expected an error"),
        }
    }

    /// Writes the own pack `cfg/personal/packs/<id>/`: its `pack.toml` and `terms.csv`.
    fn own(cfg: &Path, id: &str, name: &str, csv: &str) {
        let dir = join_rel(cfg, "personal/packs").join(id);
        write(
            &dir.join("pack.toml"),
            &format!("name = \"{id}\"\ndisplay_name = \"{name}\"\nlists = [\"terms.csv\"]\n"),
        );
        write(&dir.join("terms.csv"), csv);
    }

    /// `demo_config` with a pack chosen by name, `public`: 레버리지 → 활용.
    fn demo_config_with_public() -> (TempDir, PathBuf) {
        let (t, cfg) = demo_config();
        write(
            &cfg.join("config.toml"),
            "default_packs = [\"packs/demo\"]\nnamed_packs = [\"packs/public\"]\n",
        );
        write(
            &join_rel(&cfg, "packs/public/pack.toml"),
            "name = \"public\"\nlists = [\"terms.csv\"]\n",
        );
        write(
            &join_rel(&cfg, "packs/public/terms.csv"),
            "term,regex,gloss,action\n레버리지,,활용,replace\n",
        );
        (t, cfg)
    }

    fn pack_with(cfg: &Path, dir: &str, extra: &str) {
        write(
            &cfg.join(dir).join("pack.toml"),
            &format!("name = \"x\"\nlists = [\"terms.csv\", \"more.csv\"]\n{extra}"),
        );
    }

    #[test]
    fn public_key_is_known() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/pack.toml"),
            "name = \"demo\"\nlists = [\"terms.csv\"]\npublic = true\n",
        );
        let l = load(&opts(&cfg)).unwrap();
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);
    }

    #[test]
    fn public_packs_lists_only_marked_packs() {
        let tmp = TempDir::new().unwrap();
        let cfg = tmp.path();
        write(
            &cfg.join("config.toml"),
            "default_packs = [\"packs/a\", \"packs/b\"]\nnamed_packs = [\"packs/c\", \"packs/d\"]\n",
        );
        pack_with(cfg, "packs/a", "public = true\n");
        pack_with(cfg, "packs/b", "");
        pack_with(cfg, "packs/c", "public = true\n");
        pack_with(cfg, "packs/d", "public = false\n");
        let found = public_packs(cfg);
        assert_eq!(found.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["a", "c"]);
        assert_eq!(found[0].lists, ["terms.csv", "more.csv"]);
        assert_eq!(found[1].dir, join_rel(cfg, "packs/c"));
    }

    #[test]
    fn a_repeated_public_id_keeps_the_first() {
        let tmp = TempDir::new().unwrap();
        let cfg = tmp.path();
        write(
            &cfg.join("config.toml"),
            "default_packs = [\"packs/a\"]\nnamed_packs = [\"other/a\"]\n",
        );
        pack_with(cfg, "packs/a", "public = true\n");
        pack_with(cfg, "other/a", "public = true\n");
        let found = public_packs(cfg);
        assert_eq!(found.len(), 1);
        assert!(found[0].default);
        assert_eq!(found[0].dir, join_rel(cfg, "packs/a"));
    }

    #[test]
    fn a_pack_that_cannot_be_read_is_not_public() {
        let tmp = TempDir::new().unwrap();
        let cfg = tmp.path();
        write(&cfg.join("config.toml"), "default_packs = [\"packs/a\", \"packs/gone\"]\n");
        write(&join_rel(cfg, "packs/a/pack.toml"), "this is not toml [");
        assert!(public_packs(cfg).is_empty());
        assert!(public_packs(&cfg.join("nowhere")).is_empty());
    }

    #[test]
    fn own_packs_are_found_by_reading_their_folder() {
        let (_t, cfg) = demo_config();
        own(&cfg, "blog", "블로그", "term,regex,gloss,action,source\n플릿,,,keep,t\n");
        write(&join_rel(&cfg, "personal/packs/Bad Id/pack.toml"), "name = \"x\"\nlists = []\n");
        fs::create_dir_all(join_rel(&cfg, "personal/packs/empty")).unwrap(); // no pack.toml
        let found = own_packs(&join_rel(&cfg, "personal/packs")).unwrap();
        assert_eq!(
            found.iter().map(|p| (p.id.as_str(), p.name.as_str())).collect::<Vec<_>>(),
            [("blog", "블로그")]
        );
        assert!(own_packs(&cfg.join("nowhere")).unwrap().is_empty());
    }

    #[test]
    fn an_own_pack_loads_only_when_named_and_after_the_personal_rows() {
        // demo: 플릿 → 전장비 (replace). personal: 플릿 → 장비 (replace). blog: 플릿 keep.
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "personal/terms.csv"),
            "term,regex,gloss,action,source\n플릿,,장비,replace,t\n",
        );
        own(&cfg, "blog", "블로그", "term,regex,gloss,action,source\n플릿,,,keep,t\n");
        let mut o = opts(&cfg);
        o.personal_dir = Some(cfg.join("personal"));
        let without = load(&o).unwrap();
        assert_eq!(without.terms.iter().find(|t| t.term == "플릿").unwrap().gloss, "장비");
        assert!(without.chosen_ids.is_empty());
        o.packs = vec!["blog".into()];
        let with = load(&o).unwrap();
        assert_eq!(with.terms.iter().find(|t| t.term == "플릿").unwrap().action, Action::Keep);
        assert_eq!(with.chosen_ids, ["blog"]);
        assert_eq!(with.origin("플릿"), Some("personal"));
    }

    #[test]
    fn an_own_pack_loads_when_the_default_packs_are_off() {
        let (_t, cfg) = demo_config();
        own(&cfg, "blog", "블로그", "term,regex,gloss,action,source\n레버리지,,활용,replace,t\n");
        let mut o = opts(&cfg);
        o.default_packs = false;
        o.personal_dir = Some(cfg.join("personal"));
        o.packs = vec!["blog".into()];
        let l = load(&o).unwrap();
        assert_eq!(names(&l), ["레버리지"]);
    }

    #[test]
    fn an_unknown_pack_lists_the_free_and_the_own_packs() {
        let (_t, cfg) = demo_config_with_public();
        own(&cfg, "blog", "블로그", "term,regex,gloss,action,source\n플릿,,,keep,t\n");
        let mut o = opts(&cfg);
        o.personal_dir = Some(cfg.join("personal"));
        o.packs = vec!["nope".into()];
        assert_eq!(
            err(load(&o)),
            "unknown pack `nope`; packs chosen by name: public; your own packs: blog"
        );
        // With no pack chosen by name in the config, the first part names the config file.
        let (_t2, bare) = demo_config();
        own(&bare, "blog", "블로그", "term,regex,gloss,action,source\n플릿,,,keep,t\n");
        let mut o = opts(&bare);
        o.personal_dir = Some(bare.join("personal"));
        o.packs = vec!["nope".into()];
        assert_eq!(
            err(load(&o)),
            format!(
                "unknown pack `nope`; no packs chosen by name in {}; your own packs: blog",
                bare.join("config.toml").display()
            )
        );
        // With no own packs the message is today's.
        let mut o = opts(&cfg);
        o.personal_dir = Some(cfg.join("nowhere"));
        o.packs = vec!["nope".into()];
        assert_eq!(err(load(&o)), "unknown pack `nope`; packs chosen by name: public");
    }

    #[test]
    fn an_own_pack_with_the_id_of_a_free_pack_is_used_with_a_warning() {
        let (_t, cfg) = demo_config_with_public();
        own(&cfg, "public", "내 공개 글", "term,regex,gloss,action,source\n레버리지,,,keep,t\n");
        let mut o = opts(&cfg);
        o.personal_dir = Some(cfg.join("personal"));
        o.packs = vec!["public".into()];
        let l = load(&o).unwrap();
        assert_eq!(l.terms.iter().find(|t| t.term == "레버리지").unwrap().action, Action::Keep);
        assert!(
            l.warnings.iter().any(|w| w
                == "pack `public` is both one of your own packs and a pack in the word lists; \
                    your own pack was used"),
            "{:?}",
            l.warnings
        );
        // Without the own pack the free pack is used, with no such warning.
        o.personal_dir = Some(cfg.join("nowhere"));
        let l = load(&o).unwrap();
        assert_eq!(l.terms.iter().find(|t| t.term == "레버리지").unwrap().gloss, "활용");
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);
    }

    #[test]
    fn an_own_pack_serves_both_languages() {
        let (_t, cfg) = demo_config();
        own(&cfg, "talk", "research talk", "term,regex,gloss,action,source\nleverage,,,keep,t\n");
        for language in [Language::English, Language::Korean] {
            let mut o = opts(&cfg);
            o.personal_dir = Some(cfg.join("personal"));
            o.packs = vec!["talk".into()];
            o.language = Some(language);
            let l = load(&o).unwrap();
            assert_eq!(
                l.terms.iter().find(|t| t.term == "leverage").unwrap().action,
                Action::Keep,
                "{language:?}"
            );
            assert!(l.document_warnings.is_empty(), "{:?}", l.document_warnings);
            assert_eq!(l.chosen_ids, ["talk"]);
        }
    }

    #[test]
    fn an_own_pack_keeps_its_rows_in_terms_csv_only() {
        // A pack made by hand that names another file: only terms.csv is read, with a warning.
        let (_t, cfg) = demo_config();
        let dir = join_rel(&cfg, "personal/packs/hand");
        write(
            &dir.join("pack.toml"),
            "name = \"hand\"\nlists = [\"words.csv\", \"terms.csv\"]\n",
        );
        write(&dir.join("words.csv"), "term,regex,gloss,action,source\n플릿,,,keep,t\n");
        write(&dir.join("terms.csv"), "term,regex,gloss,action,source\n레버리지,,활용,replace,t\n");
        let mut o = opts(&cfg);
        o.personal_dir = Some(cfg.join("personal"));
        o.packs = vec!["hand".into()];
        let l = load(&o).unwrap();
        assert_eq!(l.terms.iter().find(|t| t.term == "플릿").unwrap().action, Action::Replace);
        assert_eq!(l.terms.iter().find(|t| t.term == "레버리지").unwrap().gloss, "활용");
        assert!(
            l.warnings.iter().any(|w| w
                == "your pack `hand` names `words.csv` in its pack.toml; a pack of your own \
                    keeps its rows in terms.csv, so that file was not read"),
            "{:?}",
            l.warnings
        );
        // The pack this program writes gives no such warning.
        own(&cfg, "blog", "블로그", "term,regex,gloss,action,source\n플릿,,,keep,t\n");
        o.packs = vec!["blog".into()];
        assert!(load(&o).unwrap().warnings.is_empty());
    }

    #[test]
    fn pack_ids_are_the_default_folder_names_and_the_named_ids() {
        let (_t, cfg) = demo_config_with_public();
        assert_eq!(pack_ids(&cfg).unwrap(), ["demo", "public"]);
        assert!(pack_ids(&cfg.join("nowhere")).unwrap().is_empty());
    }

    #[test]
    fn a_default_pack_loads() {
        let (_t, cfg) = demo_config();
        let l = load(&opts(&cfg)).unwrap();
        assert!(l.terms.iter().any(|t| t.term == "플릿"));
        assert!(l.terms.iter().all(|t| matches!(
            t.action,
            silverplate_core::Action::Explain | silverplate_core::Action::Replace
        )));
        assert_eq!(l.greeting.as_deref(), Some("hello!"));
        assert_eq!(l.farewell.as_deref(), Some("bye!"));
        assert!(l.warnings.is_empty());
    }

    #[test]
    fn a_missing_config_is_an_error_naming_it() {
        let tmp = TempDir::new().unwrap();
        let e = err(load(&opts(&tmp.path().join("nope"))));
        assert!(e.contains("config.toml"), "{e}");
        assert!(e.contains("--no-default-terms"), "{e}");
    }

    #[test]
    fn no_default_terms_skips_the_config() {
        let tmp = TempDir::new().unwrap();
        let mut o = opts(&tmp.path().join("nope"));
        o.default_packs = false;
        let l = load(&o).unwrap();
        assert_eq!(l.terms.len(), 0);
    }

    #[test]
    fn a_missing_pack_a_broken_pack_toml_and_an_empty_pack_are_errors() {
        // missing pack folder
        let (_t, cfg) = demo_config();
        fs::remove_dir_all(join_rel(&cfg, "packs/demo")).unwrap();
        let e = err(load(&opts(&cfg)));
        assert!(e.contains(&native("packs/demo")), "{e}");

        // broken pack.toml (missing required `lists`)
        let (_t, cfg) = demo_config();
        write(&join_rel(&cfg, "packs/demo/pack.toml"), "name = \"demo\"\n");
        let e = err(load(&opts(&cfg)));
        assert!(e.contains(&native("packs/demo")), "{e}");
        assert!(e.contains("pack.toml"), "{e}");

        // empty pack
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/terms.csv"),
            "term,regex,gloss,action\n",
        );
        let e = err(load(&opts(&cfg)));
        assert!(e.contains(&native("packs/demo")), "{e}");
    }

    #[test]
    fn a_pack_folder_without_pack_toml_is_an_error_naming_the_path() {
        let (_t, cfg) = demo_config();
        fs::remove_file(join_rel(&cfg, "packs/demo/pack.toml")).unwrap();
        let e = err(load(&opts(&cfg)));
        assert!(e.contains(&native("packs/demo/pack.toml")), "{e}");
    }

    #[test]
    fn a_listed_csv_that_does_not_exist_is_an_error_naming_it() {
        let (_t, cfg) = demo_config();
        fs::remove_file(join_rel(&cfg, "packs/demo/terms.csv")).unwrap();
        let e = err(load(&opts(&cfg)));
        assert!(e.contains(&native("packs/demo/terms.csv")), "{e}");
    }

    #[test]
    fn an_empty_default_packs_list_warns() {
        let (_t, cfg) = demo_config();
        write(&cfg.join("config.toml"), "default_packs = []\n");
        let l = load(&opts(&cfg)).unwrap();
        assert_eq!(l.terms.len(), 0);
        let want = format!(
            "{}: default_packs is empty; no default word lists are loaded",
            cfg.join("config.toml").display()
        );
        assert_eq!(l.warnings, [want]);
    }

    #[test]
    fn an_empty_project_file_means_the_defaults() {
        let (t, cfg) = demo_config();
        let proj = t.path().join("proj");
        write(&proj.join(".silverplate.toml"), "");
        let mut o = opts(&cfg);
        o.project_dir = Some(proj);
        let l = load(&o).unwrap();
        assert_eq!(names(&l), ["플릿", "커밋"]);
        assert!(l.warnings.is_empty());
    }

    #[test]
    fn a_project_file_adds_packs_and_terms_relative_to_itself() {
        let (t, cfg) = demo_config();
        let proj = t.path().join("proj");
        write(
            &proj.join(".silverplate.toml"),
            "packs = [\"../team\"]\nterms = [\"glossary.csv\"]\n",
        );
        write(
            &join_rel(t.path(), "team/pack.toml"),
            "name = \"team\"\nlists = [\"t.csv\"]\n",
        );
        write(
            &join_rel(t.path(), "team/t.csv"),
            "term,regex,gloss,action\nBH-FDR,,,explain\n",
        );
        write(
            &proj.join("glossary.csv"),
            "term,regex,gloss,action\n전장비,,,explain\n",
        );
        let mut o = opts(&cfg);
        o.project_dir = Some(proj);
        let l = load(&o).unwrap();
        assert_eq!(names(&l), ["플릿", "커밋", "BH-FDR", "전장비"]);
    }

    #[test]
    fn default_packs_false_in_the_project_file_skips_the_config() {
        let tmp = TempDir::new().unwrap();
        let proj = tmp.path().join("proj");
        write(&proj.join(".silverplate.toml"), "default_packs = false\n");
        let mut o = opts(&tmp.path().join("no-config-here"));
        o.project_dir = Some(proj);
        let l = load(&o).unwrap();
        assert_eq!(l.terms.len(), 0);
    }

    #[test]
    fn unknown_keys_warn_in_every_file() {
        let (t, cfg) = demo_config();
        write(
            &cfg.join("config.toml"),
            "default_packs = [\"packs/demo\"]\nextra = 1\n",
        );
        write(
            &join_rel(&cfg, "packs/demo/pack.toml"),
            "name = \"demo\"\nlists = [\"terms.csv\"]\nprofile = \"x\"\n",
        );
        let proj = t.path().join("proj");
        write(&proj.join(".silverplate.toml"), "color = true\n");
        let mut o = opts(&cfg);
        o.project_dir = Some(proj.clone());
        let l = load(&o).unwrap();
        assert_eq!(
            l.warnings,
            [
                format!(
                    "{}: unknown key `extra` ignored",
                    cfg.join("config.toml").display()
                ),
                format!(
                    "{}: unknown key `color` ignored",
                    proj.join(".silverplate.toml").display()
                ),
                format!(
                    "{}: unknown key `profile` ignored",
                    join_rel(&cfg, "packs/demo/pack.toml").display()
                ),
            ]
        );
    }

    #[test]
    fn a_reader_history_is_loaded_with_the_reader() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "readers/technology-leader/pack.toml"),
            "name = \"technology-leader\"\nlists = []\nguide = \"guide.md\"\nhistory = \"history.md\"\n",
        );
        write(&join_rel(&cfg, "readers/technology-leader/guide.md"), "C");
        write(
            &join_rel(&cfg, "readers/technology-leader/history.md"),
            "- 2026-11-11 · fixed",
        );
        let mut o = opts(&cfg);
        o.reader = Some("technology-leader".into());
        let l = load(&o).unwrap();
        assert_eq!(l.history.as_deref(), Some("- 2026-11-11 · fixed"));
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);
        assert_eq!(load(&opts(&cfg)).unwrap().history, None);
    }

    #[test]
    fn a_blank_history_warns_and_is_left_out() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "readers/technology-leader/pack.toml"),
            "name = \"technology-leader\"\nlists = []\nguide = \"guide.md\"\nhistory = \"history.md\"\n",
        );
        write(&join_rel(&cfg, "readers/technology-leader/guide.md"), "C");
        write(&join_rel(&cfg, "readers/technology-leader/history.md"), " \n\n");
        let mut o = opts(&cfg);
        o.reader = Some("technology-leader".into());
        let l = load(&o).unwrap();
        assert_eq!(l.history, None);
        assert_eq!(
            l.warnings,
            [format!(
                "{}: the history file is empty",
                join_rel(&cfg, "readers/technology-leader/history.md").display()
            )]
        );
    }

    #[test]
    fn history_in_a_pack_that_is_not_a_reader_is_an_error() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/pack.toml"),
            "name = \"demo\"\nlists = [\"terms.csv\"]\nhistory = \"history.md\"\n",
        );
        write(&join_rel(&cfg, "packs/demo/history.md"), "H");
        let e = err(load(&opts(&cfg)));
        assert!(
            e.contains(&native("packs/demo/pack.toml: history is read only in a reader's pack.toml")),
            "{e}"
        );
    }

    #[test]
    fn a_missing_history_file_is_an_error_naming_it() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "readers/technology-leader/pack.toml"),
            "name = \"technology-leader\"\nlists = []\nguide = \"guide.md\"\nhistory = \"history.md\"\n",
        );
        write(&join_rel(&cfg, "readers/technology-leader/guide.md"), "C");
        let mut o = opts(&cfg);
        o.reader = Some("technology-leader".into());
        let e = err(load(&o));
        assert!(e.contains(&native("readers/technology-leader/history.md")), "{e}");
    }

    #[test]
    fn a_misspelt_guide_key_in_a_reader_pack_warns() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "readers/it-reader/pack.toml"),
            "name = \"it-reader\"\nlists = []\nguide = \"guide.md\"\nmanagment_guide = \"m.md\"\n",
        );
        write(&join_rel(&cfg, "readers/it-reader/guide.md"), "C");
        let mut o = opts(&cfg);
        o.reader = Some("it-reader".into());
        let l = load(&o).unwrap();
        assert_eq!(
            l.warnings,
            [format!(
                "{}: unknown key `managment_guide` ignored",
                join_rel(&cfg, "readers/it-reader/pack.toml").display()
            )]
        );
    }

    #[test]
    fn sources_load_in_order() {
        let (t, cfg) = demo_config();
        let proj = t.path().join("proj");
        write(
            &proj.join(".silverplate.toml"),
            "packs = [\"pk\"]\nterms = [\"g.csv\"]\n",
        );
        write(
            &join_rel(&proj, "pk/pack.toml"),
            "name = \"pk\"\nlists = [\"a.csv\"]\n",
        );
        write(
            &join_rel(&proj, "pk/a.csv"),
            "term,regex,gloss,action\nB,,,explain\n",
        );
        write(
            &proj.join("g.csv"),
            "term,regex,gloss,action\nC,,,explain\n",
        );
        write(
            &proj.join(".jargon-terms.csv"),
            "term,regex,gloss,action\nD,,,explain\n",
        );
        let extra = t.path().join("extra.csv");
        write(&extra, "term,regex,gloss,action\nE,,,explain\n");
        let mut o = opts(&cfg);
        o.project_dir = Some(proj);
        o.extra_terms = vec![extra];
        let l = load(&o).unwrap();
        assert_eq!(names(&l), ["플릿", "커밋", "B", "C", "D", "E"]);
    }

    #[test]
    fn origins_name_the_list_each_row_came_from() {
        let (t, cfg) = demo_config();
        let csv = |term: &str| format!("term,regex,gloss,action\n{term},,,explain\n");
        write(
            &cfg.join("config.toml"),
            "default_packs = [\"packs/a\", \"packs/b\"]\nnamed_packs = [\"packs/n\"]\n",
        );
        write(&join_rel(&cfg, "packs/a/pack.toml"), "name = \"a\"\nlists = [\"t.csv\"]\n");
        write(&join_rel(&cfg, "packs/a/t.csv"), &csv("x"));
        write(&join_rel(&cfg, "packs/b/pack.toml"), "name = \"b\"\nlists = [\"t.csv\"]\n");
        write(
            &join_rel(&cfg, "packs/b/t.csv"),
            "term,regex,gloss,action\nx,,,explain\ny,,,explain\n",
        );
        write(&join_rel(&cfg, "packs/n/pack.toml"), "name = \"n\"\nlists = [\"t.csv\"]\n");
        write(&join_rel(&cfg, "packs/n/t.csv"), &csv("w"));
        reader(&cfg, "r", "name = \"r\"\nlists = [\"terms.csv\"]\n", &csv("z"));
        let proj = t.path().join("proj");
        write(&proj.join(".jargon-terms.csv"), &csv("v"));
        let extra = t.path().join("extra.csv");
        write(&extra, &csv("u"));
        let mut o = choose(&cfg, &["n"]);
        o.project_dir = Some(proj);
        o.extra_terms = vec![extra];
        o.reader = Some("r".into());
        let l = load(&o).unwrap();
        assert_eq!(l.origin("x"), Some("b"));
        assert_eq!(l.origin("X"), Some("b"));
        assert_eq!(l.origin("y"), Some("b"));
        assert_eq!(l.origin("z"), Some("reader:r"));
        assert_eq!(l.origin("w"), Some("n"));
        assert_eq!(l.origin("v"), Some("project"));
        assert_eq!(l.origin("u"), Some("--terms"));
        assert_eq!(l.origin("nope"), None);
    }

    #[test]
    fn chosen_ids_list_the_packs_that_loaded() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["ko", "en"]);
        named_pack(&cfg, "ko", "language = \"ko\"\nguide = \"g.md\"\n", &[("g.md", "K")]);
        named_pack(&cfg, "en", "language = \"en\"\nguide = \"g.md\"\n", &[("g.md", "E")]);
        let mut o = choose(&cfg, &["ko", "en"]);
        o.language = Some(Language::Korean);
        assert_eq!(load(&o).unwrap().chosen_ids, ["ko"]);
    }

    #[test]
    fn a_later_list_replaces_a_pack_row_with_the_same_word() {
        let (t, cfg) = demo_config();
        let extra = t.path().join("extra.csv");
        write(&extra, "term,regex,gloss,action\n플릿,,새 이름,replace\n");
        let mut o = opts(&cfg);
        o.extra_terms = vec![extra];
        let l = load(&o).unwrap();
        assert_eq!(names(&l), ["플릿", "커밋"]);
        assert_eq!(l.terms.iter().next().unwrap().gloss, "새 이름");
    }

    #[test]
    fn home_is_home_then_the_windows_profile() {
        use std::ffi::OsString;
        let os = |s: &str| Some(OsString::from(s));
        assert_eq!(home_of(os("/h"), os(r"C:\Users\k")), PathBuf::from("/h"));
        // A Windows that sets no HOME, or an empty one, uses USERPROFILE.
        assert_eq!(home_of(None, os(r"C:\Users\k")), PathBuf::from(r"C:\Users\k"));
        assert_eq!(home_of(os(""), os(r"C:\Users\k")), PathBuf::from(r"C:\Users\k"));
        assert_eq!(home_of(None, os("")), PathBuf::new());
        assert_eq!(home_of(None, None), PathBuf::new());
    }

    #[test]
    fn config_dir_follows_xdg() {
        let home = Path::new("/h");
        assert_eq!(
            config_dir_from(Some("/x"), home),
            PathBuf::from("/x/silverplate")
        );
        assert_eq!(
            config_dir_from(Some(""), home),
            PathBuf::from("/h/.config/silverplate")
        );
        assert_eq!(
            config_dir_from(None, home),
            PathBuf::from("/h/.config/silverplate")
        );
    }

    #[test]
    fn the_project_root_is_the_nearest_marked_folder() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("a");
        let deep = join_rel(&root, "b/c");
        fs::create_dir_all(&deep).unwrap();
        write(&root.join(".jargon-terms.csv"), "term,regex,gloss,action\n");
        assert_eq!(find_project_root(&deep), Some(root.clone()));
        write(&join_rel(&root, "b/.silverplate.toml"), "");
        assert_eq!(find_project_root(&deep), Some(root.join("b")));
        assert_eq!(find_project_root(&root.join("b")), Some(root.join("b")));
    }

    #[test]
    fn a_non_utf8_csv_is_an_error_naming_it() {
        let (t, cfg) = demo_config();
        let extra = t.path().join("latin1.csv");
        fs::write(&extra, b"term,regex,gloss,action\ncaf\xe9,,,explain\n").unwrap();
        let mut o = opts(&cfg);
        o.extra_terms = vec![extra];
        let e = err(load(&o));
        assert!(e.contains("latin1.csv: not UTF-8"), "{e}");
    }

    #[test]
    fn a_bad_regex_in_a_csv_is_an_error_naming_the_file() {
        let (t, cfg) = demo_config();
        let extra = t.path().join("bad.csv");
        write(&extra, "term,regex,gloss,action\nX,[unclosed,,explain\n");
        let mut o = opts(&cfg);
        o.extra_terms = vec![extra];
        let e = err(load(&o));
        assert!(e.contains("bad.csv"), "{e}");
        assert!(e.contains("bad regex"), "{e}");
    }

    #[test]
    fn the_first_pack_that_has_a_greeting_or_farewell_supplies_it() {
        let (_t, cfg) = demo_config();
        write(
            &cfg.join("config.toml"),
            "default_packs = [\"packs/plain\", \"packs/demo\", \"packs/late\"]\n",
        );
        write(
            &join_rel(&cfg, "packs/plain/pack.toml"),
            "name = \"plain\"\nlists = [\"t.csv\"]\n",
        );
        write(&join_rel(&cfg, "packs/plain/t.csv"), DEMO_CSV);
        write(
            &join_rel(&cfg, "packs/late/pack.toml"),
            "name = \"late\"\nlists = [\"t.csv\"]\ngreeting = \"late hi\"\nfarewell = \"late bye\"\n",
        );
        write(&join_rel(&cfg, "packs/late/t.csv"), DEMO_CSV);
        let l = load(&opts(&cfg)).unwrap();
        assert_eq!(l.greeting.as_deref(), Some("hello!"));
        assert_eq!(l.farewell.as_deref(), Some("bye!"));
    }

    #[test]
    fn a_broken_project_file_is_an_error_naming_it() {
        let (t, cfg) = demo_config();
        let proj = t.path().join("proj");
        write(&proj.join(".silverplate.toml"), "packs = [\n");
        let mut o = opts(&cfg);
        o.project_dir = Some(proj);
        let e = err(load(&o));
        assert!(e.contains(&native("proj/.silverplate.toml")), "{e}");
    }

    #[test]
    fn a_reader_layer_loads_last_and_can_keep_a_pack_word() {
        let (_t, cfg) = demo_config();
        reader(
            &cfg,
            "semicon-leader",
            "name = \"semicon-leader\"\nlists = [\"terms.csv\"]\n",
            "term,regex,gloss,action\n플릿,,,keep\n",
        );
        let mut o = opts(&cfg);
        o.reader = Some("semicon-leader".into());
        let l = load(&o).unwrap();
        let found =
            silverplate_core::check("플릿", silverplate_core::Format::Markdown, &l.terms).unwrap();
        assert!(found.is_empty(), "{found:?}");
        assert_eq!(l.reader.unwrap().id, "semicon-leader");
    }

    #[test]
    fn readers_are_listed_by_id_with_their_display_name() {
        let (_t, cfg) = demo_config();
        reader(
            &cfg,
            "semicon-leader",
            "name = \"x\"\ndisplay_name = \"semicon leader\"\nlists = [\"terms.csv\"]\n",
            DEMO_CSV,
        );
        reader(
            &cfg,
            "it-reader",
            "name = \"it-reader\"\nlists = [\"terms.csv\"]\n",
            DEMO_CSV,
        );
        let got: Vec<(String, String)> = readers(&cfg)
            .unwrap()
            .into_iter()
            .map(|r| (r.id, r.name))
            .collect();
        assert_eq!(
            got,
            [
                ("it-reader".to_string(), "it-reader".to_string()),
                ("semicon-leader".to_string(), "semicon leader".to_string())
            ]
        );
        assert!(readers(&cfg.join("nope")).unwrap().is_empty());
    }

    #[test]
    fn an_unknown_reader_names_the_known_ones() {
        let (_t, cfg) = demo_config();
        reader(
            &cfg,
            "it-reader",
            "name = \"it-reader\"\nlists = [\"terms.csv\"]\n",
            DEMO_CSV,
        );
        let mut o = opts(&cfg);
        o.reader = Some("ceo".into());
        let e = err(load(&o));
        assert!(e.contains("unknown reader `ceo`"), "{e}");
        assert!(e.contains("known readers: it-reader"), "{e}");
    }

    #[test]
    fn no_readers_at_all_says_so() {
        let (_t, cfg) = demo_config();
        let mut o = opts(&cfg);
        o.reader = Some("ceo".into());
        let e = err(load(&o));
        assert!(e.contains("unknown reader `ceo`; no readers in"), "{e}");
    }

    #[test]
    fn a_reader_id_with_path_characters_is_unknown() {
        let (_t, cfg) = demo_config();
        // A real reader, so `readers/` exists and `readers/../packs/demo` would resolve.
        reader(
            &cfg,
            "it-reader",
            "name = \"it-reader\"\nlists = [\"terms.csv\"]\n",
            DEMO_CSV,
        );
        assert!(join_rel(&cfg, "readers/../packs/demo/pack.toml").is_file());
        for id in ["../packs/demo", "a/b", "", ".", "..", "IT reader", "-x"] {
            let mut o = opts(&cfg);
            o.reader = Some(id.into());
            let e = err(load(&o));
            assert!(e.contains(&format!("unknown reader `{id}`")), "{id}: {e}");
            assert!(e.contains("known readers: it-reader"), "{id}: {e}");
        }
    }

    #[test]
    fn guides_load_in_layer_order() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/pack.toml"),
            "name = \"demo\"\nlists = [\"terms.csv\"]\nguide = \"guide.md\"\n",
        );
        write(&join_rel(&cfg, "packs/demo/guide.md"), "pack guide");
        reader(
            &cfg,
            "it-reader",
            "name = \"it-reader\"\nlists = [\"terms.csv\"]\nguide = \"guide.md\"\n",
            DEMO_CSV,
        );
        write(&join_rel(&cfg, "readers/it-reader/guide.md"), "reader guide");
        let mut o = opts(&cfg);
        o.reader = Some("it-reader".into());
        let l = load(&o).unwrap();
        assert_eq!(l.guides, ["pack guide", "reader guide"]);
    }

    /// Demo pack with all three guides (`A`, `M`, `E`).
    fn guided_config() -> (TempDir, PathBuf) {
        let (t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/pack.toml"),
            "name = \"demo\"\nlists = [\"terms.csv\"]\nguide = \"guide.md\"\n\
             management_guide = \"m.md\"\nengineer_guide = \"e.md\"\n",
        );
        write(&join_rel(&cfg, "packs/demo/guide.md"), "A");
        write(&join_rel(&cfg, "packs/demo/m.md"), "M");
        write(&join_rel(&cfg, "packs/demo/e.md"), "E");
        (t, cfg)
    }

    #[test]
    fn guides_follow_the_audience() {
        let (_t, cfg) = guided_config();
        assert_eq!(load(&opts(&cfg)).unwrap().guides, ["A", "M"]);

        reader(
            &cfg,
            "it-reader",
            "name = \"it-reader\"\nlists = [\"terms.csv\"]\nguide = \"guide.md\"\n",
            DEMO_CSV,
        );
        write(&join_rel(&cfg, "readers/it-reader/guide.md"), "C");
        let mut o = opts(&cfg);
        o.reader = Some("it-reader".into());
        assert_eq!(load(&o).unwrap().guides, ["A", "M", "C"]);

        reader(
            &cfg,
            "process-engineer",
            "name = \"process-engineer\"\nlists = [\"terms.csv\"]\nguide = \"guide.md\"\n\
             audience = \"engineer\"\n",
            DEMO_CSV,
        );
        write(&join_rel(&cfg, "readers/process-engineer/guide.md"), "R");
        o.reader = Some("process-engineer".into());
        assert_eq!(load(&o).unwrap().guides, ["A", "E", "R"]);
    }

    #[test]
    fn every_declared_guide_must_exist() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/pack.toml"),
            "name = \"demo\"\nlists = [\"terms.csv\"]\nengineer_guide = \"e.md\"\n",
        );
        let e = err(load(&opts(&cfg)));
        assert!(e.contains(&native("packs/demo/e.md")), "{e}");
    }

    #[test]
    fn a_guide_only_pack_and_a_guide_only_reader_load() {
        let (_t, cfg) = demo_config();
        let plain = names(&load(&opts(&cfg)).unwrap());
        write(
            &cfg.join("config.toml"),
            "default_packs = [\"packs/base\", \"packs/demo\"]\n",
        );
        write(
            &join_rel(&cfg, "packs/base/pack.toml"),
            "name = \"base\"\nlists = []\nguide = \"guide.md\"\n",
        );
        write(&join_rel(&cfg, "packs/base/guide.md"), "B");
        write(
            &join_rel(&cfg, "readers/it-reader/pack.toml"),
            "name = \"it-reader\"\nlists = []\nguide = \"guide.md\"\n",
        );
        write(&join_rel(&cfg, "readers/it-reader/guide.md"), "C");
        let mut o = opts(&cfg);
        o.reader = Some("it-reader".into());
        let l = load(&o).unwrap();
        assert_eq!(l.guides, ["B", "C"]);
        assert_eq!(names(&l), plain);
    }

    #[test]
    fn a_pack_with_no_rows_and_no_guide_is_an_error() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/pack.toml"),
            "name = \"demo\"\nlists = []\n",
        );
        let e = err(load(&opts(&cfg)));
        assert!(e.contains("pack loads no terms and no guide"), "{e}");
    }

    #[test]
    fn a_pack_that_names_lists_and_loads_no_rows_is_an_error_even_with_a_guide() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/pack.toml"),
            "name = \"demo\"\nlists = [\"terms.csv\"]\nguide = \"guide.md\"\n",
        );
        write(&join_rel(&cfg, "packs/demo/guide.md"), "G");
        write(
            &join_rel(&cfg, "packs/demo/terms.csv"),
            "term,regex,gloss,action\n",
        );
        let e = err(load(&opts(&cfg)));
        assert!(e.contains(&native("packs/demo: pack loads no terms")), "{e}");
        assert!(!e.contains("and no guide"), "{e}");
    }

    const AUDIENCE_CSV: &str =
        "term,regex,gloss,action,audience\n플릿,,전장비,replace,\nKPI,,핵심 지표,replace,management\n";

    #[test]
    fn a_reader_states_its_audience() {
        let (_t, cfg) = demo_config();
        reader(
            &cfg,
            "it-reader",
            "name = \"it-reader\"\nlists = [\"terms.csv\"]\n",
            DEMO_CSV,
        );
        reader(
            &cfg,
            "process-engineer",
            "name = \"p\"\nlists = [\"terms.csv\"]\naudience = \"engineer\"\n",
            DEMO_CSV,
        );
        let got: Vec<Audience> = readers(&cfg)
            .unwrap()
            .into_iter()
            .map(|r| r.audience)
            .collect();
        assert_eq!(got, [Audience::Management, Audience::Engineer]);
        let mut o = opts(&cfg);
        o.reader = Some("process-engineer".into());
        assert_eq!(load(&o).unwrap().audience, Audience::Engineer);
        assert_eq!(load(&opts(&cfg)).unwrap().audience, Audience::Management);
    }

    #[test]
    fn an_unknown_reader_audience_is_an_error_naming_the_file() {
        let (_t, cfg) = demo_config();
        reader(
            &cfg,
            "x",
            "name = \"x\"\nlists = [\"terms.csv\"]\naudience = \"engineers\"\n",
            DEMO_CSV,
        );
        let e = readers(&cfg).unwrap_err().0;
        assert!(e.contains(&native("readers/x/pack.toml")), "{e}");
        assert!(e.contains("audience must be management or engineer"), "{e}");
        let mut o = opts(&cfg);
        o.reader = Some("x".into());
        let e = err(load(&o));
        assert!(e.contains(&native("readers/x/pack.toml")), "{e}");
        assert!(e.contains("audience must be management or engineer"), "{e}");
    }

    #[test]
    fn an_engineer_reader_drops_management_rows() {
        let (_t, cfg) = demo_config();
        write(&join_rel(&cfg, "packs/demo/terms.csv"), AUDIENCE_CSV);
        reader(
            &cfg,
            "developer",
            "name = \"d\"\nlists = [\"terms.csv\"]\naudience = \"engineer\"\n",
            "term,regex,gloss,action\nBH-FDR,,,explain\n",
        );
        assert_eq!(names(&load(&opts(&cfg)).unwrap()), ["플릿", "KPI"]);
        let mut o = opts(&cfg);
        o.reader = Some("developer".into());
        assert_eq!(names(&load(&o).unwrap()), ["플릿", "BH-FDR"]);
    }

    #[test]
    fn a_later_management_row_does_not_erase_an_earlier_row_for_engineers() {
        let (t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/terms.csv"),
            "term,regex,gloss,action,audience\n플릿,,전장비,replace,\n",
        );
        let extra = t.path().join("extra.csv");
        write(
            &extra,
            "term,regex,gloss,action,audience\n플릿,,다른 말,replace,management\n",
        );
        reader(
            &cfg,
            "developer",
            "name = \"d\"\nlists = [\"terms.csv\"]\naudience = \"engineer\"\n",
            "term,regex,gloss,action\nBH-FDR,,,explain\n",
        );
        let gloss = |l: &Loaded| {
            l.terms
                .iter()
                .find(|t| t.term == "플릿")
                .unwrap()
                .gloss
                .clone()
        };
        let mut o = opts(&cfg);
        o.extra_terms = vec![extra];
        o.reader = Some("developer".into());
        assert_eq!(gloss(&load(&o).unwrap()), "전장비");
        o.reader = None;
        assert_eq!(gloss(&load(&o).unwrap()), "다른 말");
    }

    #[test]
    fn a_pack_of_management_rows_loads_for_an_engineer_reader() {
        let (_t, cfg) = demo_config();
        write(
            &cfg.join("config.toml"),
            "default_packs = [\"packs/demo\", \"packs/mgmt\"]\n",
        );
        write(
            &join_rel(&cfg, "packs/mgmt/pack.toml"),
            "name = \"mgmt\"\nlists = [\"t.csv\"]\n",
        );
        write(
            &join_rel(&cfg, "packs/mgmt/t.csv"),
            "term,regex,gloss,action,audience\nKPI,,,explain,management\n",
        );
        reader(
            &cfg,
            "developer",
            "name = \"d\"\nlists = [\"terms.csv\"]\naudience = \"engineer\"\n",
            "term,regex,gloss,action\nBH-FDR,,,explain\n",
        );
        let mut o = opts(&cfg);
        o.reader = Some("developer".into());
        let l = load(&o).unwrap();
        assert!(!names(&l).contains(&"KPI".to_string()));
    }

    #[test]
    fn audience_in_a_pack_that_is_not_a_reader_is_an_error() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/pack.toml"),
            "name = \"demo\"\nlists = [\"terms.csv\"]\naudience = \"engineer\"\n",
        );
        let e = err(load(&opts(&cfg)));
        assert!(e.contains(&native("packs/demo/pack.toml")), "{e}");
        assert!(
            e.contains("audience is read only in a reader's pack.toml"),
            "{e}"
        );
    }

    #[test]
    fn a_missing_guide_is_an_error_naming_it() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/pack.toml"),
            "name = \"demo\"\nlists = [\"terms.csv\"]\nguide = \"guide.md\"\n",
        );
        let e = err(load(&opts(&cfg)));
        assert!(e.contains(&native("packs/demo/guide.md")), "{e}");
    }

    #[test]
    fn a_sound_folder_has_no_problems() {
        let (_t, cfg) = demo_config();
        reader(
            &cfg,
            "developer",
            "name = \"d\"\nlists = [\"terms.csv\"]\naudience = \"engineer\"\n",
            "term,regex,gloss,action\nBH-FDR,,,explain\n",
        );
        assert_eq!(verify_config(&cfg), Vec::<String>::new());
    }

    #[test]
    fn a_missing_config_toml_is_a_problem() {
        let tmp = TempDir::new().unwrap();
        let p = verify_config(&tmp.path().join("nope"));
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].contains("config.toml"), "{p:?}");
    }

    #[test]
    fn a_broken_reader_is_found_though_no_reader_is_asked_for() {
        let (_t, cfg) = demo_config();
        reader(
            &cfg,
            "boss",
            "name = \"b\"\nlists = [\"terms.csv\"]\naudience = \"boss\"\n",
            "term,regex,gloss,action\nKPI,,,explain\n",
        );
        let p = verify_config(&cfg);
        assert!(!p.is_empty());
        assert!(
            p.iter().any(|m| m.contains(&native("readers/boss/pack.toml"))),
            "{p:?}"
        );
    }

    #[test]
    fn a_missing_guide_is_found() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/pack.toml"),
            "name = \"demo\"\nlists = [\"terms.csv\"]\nguide = \"guide.md\"\n",
        );
        let p = verify_config(&cfg);
        assert!(p.iter().any(|m| m.contains(&native("packs/demo/guide.md"))), "{p:?}");
    }

    #[test]
    fn every_problem_is_reported_not_only_the_first() {
        let (_t, cfg) = demo_config();
        reader(
            &cfg,
            "alpha",
            "name = \"a\"\nlists = [\"gone.csv\"]\naudience = \"engineer\"\n",
            "term,regex,gloss,action\nX,,,explain\n",
        );
        reader(
            &cfg,
            "beta",
            "name = \"b\"\nlists = [\"terms.csv\"]\naudience = \"engineer\"\nguide = \"nope.md\"\n",
            "term,regex,gloss,action\nY,,,explain\n",
        );
        let p = verify_config(&cfg);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(
            p.iter().any(|m| m.contains(&native("readers/alpha/gone.csv"))),
            "{p:?}"
        );
        assert!(
            p.iter().any(|m| m.contains(&native("readers/beta/nope.md"))),
            "{p:?}"
        );
    }

    #[test]
    fn a_bad_audience_does_not_hide_another_readers_problem() {
        let (_t, cfg) = demo_config();
        reader(
            &cfg,
            "boss",
            "name = \"b\"\nlists = [\"terms.csv\"]\naudience = \"boss\"\n",
            "term,regex,gloss,action\nKPI,,,explain\n",
        );
        reader(
            &cfg,
            "dev",
            "name = \"d\"\nlists = [\"terms.csv\"]\naudience = \"engineer\"\nguide = \"nope.md\"\n",
            "term,regex,gloss,action\nY,,,explain\n",
        );
        let p = verify_config(&cfg);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(
            p.iter().any(|m| m.contains(&native("readers/boss/pack.toml"))),
            "{p:?}"
        );
        assert!(p.iter().any(|m| m.contains(&native("readers/dev/nope.md"))), "{p:?}");
    }

    #[test]
    fn a_reader_folder_without_pack_toml_is_not_a_problem() {
        let (_t, cfg) = demo_config();
        fs::create_dir_all(join_rel(&cfg, "readers/stray")).unwrap();
        assert_eq!(verify_config(&cfg), Vec::<String>::new());
    }

    /// Files beside `cfg`, so a path that leaves it loads and only the path rule stops it.
    fn outside(tmp: &Path) -> (String, String) {
        write(&tmp.join("outside.md"), "a guide from elsewhere\n");
        write(&tmp.join("outside.csv"), DEMO_CSV);
        write(
            &join_rel(tmp, "outside/pack.toml"),
            "name = \"o\"\nlists = [\"terms.csv\"]\n",
        );
        write(&join_rel(tmp, "outside/terms.csv"), DEMO_CSV);
        let abs = |name: &str| tmp.join(name).to_str().unwrap().to_string();
        (abs("outside.md"), abs("outside.csv"))
    }

    #[test]
    fn a_path_that_leaves_the_config_folder_is_a_problem_naming_the_file_and_key() {
        let pack = "packs/demo/pack.toml";
        let reader_file = "readers/dev/pack.toml";
        let probe = TempDir::new().unwrap();
        let (md, csv) = outside(probe.path());
        // (the file, its text with one bad value, the key named). Every value reads a
        // file that exists, so only the path rule can find it.
        let cases: Vec<(&str, String, &str)> = vec![
            (
                pack,
                "name = \"demo\"\nlists = [\"terms.csv\", \"../../../outside.csv\"]\n".into(),
                "lists",
            ),
            (
                pack,
                format!("name = \"demo\"\nlists = [\"terms.csv\"]\nguide = '{md}'\n"),
                "guide",
            ),
            (
                pack,
                "name = \"demo\"\nlists = [\"terms.csv\"]\n\
                 management_guide = \"../../../outside.md\"\n"
                    .into(),
                "management_guide",
            ),
            (
                pack,
                "name = \"demo\"\nlists = [\"terms.csv\"]\nengineer_guide = \"./terms.csv\"\n"
                    .into(),
                "engineer_guide",
            ),
            (
                reader_file,
                format!("name = \"d\"\nlists = ['{csv}']\n"),
                "lists",
            ),
            (
                reader_file,
                "name = \"d\"\nlists = [\"terms.csv\"]\nguide = \"../dev/../../../outside.md\"\n"
                    .into(),
                "guide",
            ),
            (
                reader_file,
                "name = \"d\"\nlists = [\"terms.csv\"]\nhistory = \"../../../outside.md\"\n".into(),
                "history",
            ),
        ];
        for (file, text, key) in cases {
            let t = TempDir::new().unwrap();
            let cfg = t.path().join("cfg");
            outside(t.path());
            write(
                &cfg.join("config.toml"),
                "default_packs = [\"packs/demo\"]\n",
            );
            write(&join_rel(&cfg, "packs/demo/terms.csv"), DEMO_CSV);
            write(
                &cfg.join(pack),
                "name = \"demo\"\nlists = [\"terms.csv\"]\n",
            );
            write(&join_rel(&cfg, "readers/dev/terms.csv"), DEMO_CSV);
            write(
                &join_rel(&cfg, "readers/dev/pack.toml"),
                "name = \"d\"\nlists = [\"terms.csv\"]\n",
            );
            write(&cfg.join(file), &text);
            // The user's own folder loads as it always did: the rule is verify's.
            let mut own = opts(&cfg);
            own.reader = file.starts_with("readers/").then(|| "dev".to_string());
            assert!(load(&own).is_ok(), "{file} {key}");
            let p = verify_config(&cfg);
            assert!(
                p.iter().any(|m| m.contains(&format!("{}: `{key}`", native(file)))),
                "{file} {key}: {p:?}"
            );
        }
        for entry in ["../outside", probe.path().join("outside").to_str().unwrap()] {
            let (_t, cfg) = demo_config();
            outside(cfg.parent().unwrap());
            write(
                &cfg.join("config.toml"),
                &format!("default_packs = [\"packs/demo\", '{entry}']\n"),
            );
            assert!(load(&opts(&cfg)).is_ok(), "{entry}");
            let p = verify_config(&cfg);
            assert!(
                p.iter()
                    .any(|m| m.contains("config.toml: `default_packs`") && m.contains(entry)),
                "{entry}: {p:?}"
            );
        }
    }

    // ---- packs chosen by name ----------------------------------------------------

    /// Rewrites `config.toml` with the demo default pack and `named_packs` naming
    /// `packs/<id>` for each id.
    fn with_named(cfg: &Path, ids: &[&str]) {
        let list: Vec<String> = ids.iter().map(|id| format!("\"packs/{id}\"")).collect();
        write(
            &cfg.join("config.toml"),
            &format!(
                "default_packs = [\"packs/demo\"]\nnamed_packs = [{}]\n",
                list.join(", ")
            ),
        );
    }

    /// Writes `cfg/packs/<id>/`: a guide-only `pack.toml` ending in `extra`, and `files`.
    fn named_pack(cfg: &Path, id: &str, extra: &str, files: &[(&str, &str)]) {
        let dir = cfg.join("packs").join(id);
        write(
            &dir.join("pack.toml"),
            &format!("name = \"{id}\"\nlists = []\n{extra}"),
        );
        for (name, text) in files {
            write(&dir.join(name), text);
        }
    }

    fn choose(cfg: &Path, ids: &[&str]) -> ListOptions {
        let mut o = opts(cfg);
        o.packs = ids.iter().map(|s| s.to_string()).collect();
        o
    }

    fn engineer(cfg: &Path, id: &str) {
        reader(
            cfg,
            id,
            &format!("name = \"{id}\"\nlists = [\"terms.csv\"]\naudience = \"engineer\"\n"),
            DEMO_CSV,
        );
    }

    #[test]
    fn a_named_pack_is_not_loaded_by_default() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        named_pack(&cfg, "story", "guide = \"g.md\"\n", &[("g.md", "S")]);
        let l = load(&opts(&cfg)).unwrap();
        assert!(!l.guides.iter().any(|g| g == "S"), "{:?}", l.guides);
        assert!(l.chosen.is_empty());
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);
    }

    #[test]
    fn a_chosen_pack_fills_chosen_not_guides() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        named_pack(
            &cfg,
            "story",
            "display_name = \"Story guide\"\nguide = \"g.md\"\n",
            &[("g.md", "S")],
        );
        let before = load(&opts(&cfg)).unwrap().guides;
        let l = load(&choose(&cfg, &["story"])).unwrap();
        assert_eq!(
            l.chosen,
            vec![ChosenGuide {
                id: "story".into(),
                name: "Story guide".into(),
                text: "S".into(),
            }]
        );
        assert_eq!(l.guides, before);
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);
    }

    #[test]
    fn a_chosen_pack_joins_guide_and_audience_guide() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        named_pack(
            &cfg,
            "story",
            "guide = \"g.md\"\nengineer_guide = \"e.md\"\n",
            &[("g.md", "G"), ("e.md", "E")],
        );
        engineer(&cfg, "eng");
        let mut o = choose(&cfg, &["story"]);
        o.reader = Some("eng".into());
        assert_eq!(load(&o).unwrap().chosen[0].text, "G\n\nE");
        let l = load(&choose(&cfg, &["story"])).unwrap();
        assert_eq!(l.chosen[0].text, "G");
        assert_eq!(l.chosen[0].name, "story");
    }

    #[test]
    fn a_chosen_pack_without_text_for_the_audience_warns() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        named_pack(
            &cfg,
            "story",
            "engineer_guide = \"e.md\"\n",
            &[("e.md", "E")],
        );
        let l = load(&choose(&cfg, &["story"])).unwrap();
        assert!(l.chosen.is_empty());
        assert_eq!(
            l.warnings,
            vec!["pack `story` has no guidance for management readers".to_string()]
        );
    }

    #[test]
    fn rows_in_a_named_pack_load_only_when_chosen() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        write(
            &join_rel(&cfg, "packs/story/pack.toml"),
            "name = \"story\"\nlists = [\"terms.csv\"]\nguide = \"g.md\"\n",
        );
        write(
            &join_rel(&cfg, "packs/story/terms.csv"),
            "term,regex,gloss,action\n플릿,,설비 전체,replace\n",
        );
        write(&join_rel(&cfg, "packs/story/g.md"), "S");
        let gloss = |o: &ListOptions| -> Vec<String> {
            let l = load(o).unwrap();
            assert!(l.warnings.is_empty(), "{:?}", l.warnings);
            l.terms
                .iter()
                .filter(|t| t.term == "플릿")
                .map(|t| t.gloss.clone())
                .collect()
        };
        assert_eq!(gloss(&opts(&cfg)), ["전장비"]);
        assert_eq!(gloss(&choose(&cfg, &["story"])), ["설비 전체"]);
    }

    #[test]
    fn a_chosen_pack_with_rows_and_no_guide_does_not_warn() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        write(&join_rel(&cfg, "packs/story/pack.toml"), "name = \"story\"\nlists = [\"t.csv\"]\n");
        write(&join_rel(&cfg, "packs/story/t.csv"), "term,regex,gloss,action\n플릿,,B,replace\n");
        let l = load(&choose(&cfg, &["story"])).unwrap();
        assert!(l.chosen.is_empty(), "{:?}", l.chosen);
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);

        // Rows only for the other audience load nothing for this one, so it still warns.
        write(
            &join_rel(&cfg, "packs/story/t.csv"),
            "term,regex,gloss,action,audience\n플릿,,B,replace,engineer\n",
        );
        let l = load(&choose(&cfg, &["story"])).unwrap();
        assert_eq!(
            l.warnings,
            vec!["pack `story` has no guidance for management readers".to_string()]
        );
    }

    #[test]
    fn the_registers_rows_win_over_other_chosen_packs() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["public", "story"]);
        for (id, extra, gloss) in [("public", "register = true\n", "P"), ("story", "", "S")] {
            write(
                &cfg.join("packs").join(id).join("pack.toml"),
                &format!("name = \"{id}\"\nlists = [\"t.csv\"]\nguide = \"g.md\"\n{extra}"),
            );
            write(
                &cfg.join("packs").join(id).join("t.csv"),
                &format!("term,regex,gloss,action\n플릿,,{gloss},replace\n"),
            );
            write(&cfg.join("packs").join(id).join("g.md"), id);
        }
        // The folder chooses the register; the caller adds a pack after it.
        let proj = cfg.parent().unwrap().join("proj");
        write(&proj.join(".silverplate.toml"), "chosen_packs = [\"public\"]\n");
        let mut o = choose(&cfg, &["story"]);
        o.project_dir = Some(proj);
        let l = load(&o).unwrap();
        let gloss: Vec<_> = l
            .terms
            .iter()
            .filter(|t| t.term == "플릿")
            .map(|t| t.gloss.clone())
            .collect();
        assert_eq!(gloss, ["P"]);
        // The guides keep the order chosen.
        let ids: Vec<&str> = l.chosen.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["public", "story"]);
    }

    #[test]
    fn a_keep_row_silences_a_chosen_packs_row_inside_its_match() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/terms.csv"),
            &format!("{DEMO_CSV}웨이퍼 맵,,,keep\n"),
        );
        with_named(&cfg, &["story"]);
        write(&join_rel(&cfg, "packs/story/pack.toml"), "name = \"story\"\nlists = [\"t.csv\"]\n");
        write(&join_rel(&cfg, "packs/story/t.csv"), "term,regex,gloss,action\n맵,,지도,replace\n");
        let l = load(&choose(&cfg, &["story"])).unwrap();
        let found = |text: &str| {
            silverplate_core::check(text, silverplate_core::Format::Markdown, &l.terms)
                .unwrap()
                .into_iter()
                .filter(|f| f.term == "맵")
                .count()
        };
        assert_eq!(found("웨이퍼 맵을 봤다."), 0);
        assert_eq!(found("맵을 봤다."), 1);
    }

    #[test]
    fn a_chosen_pack_wins_over_the_reader() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        named_pack(&cfg, "story", "", &[]);
        write(&join_rel(&cfg, "packs/story/pack.toml"), "name = \"story\"\nlists = [\"t.csv\"]\n");
        write(&join_rel(&cfg, "packs/story/t.csv"), "term,regex,gloss,action\n플릿,,B,replace\n");
        // `reader` writes its list as `terms.csv`.
        reader(&cfg, "r", "name = \"r\"\nlists = [\"terms.csv\"]\n", "term,regex,gloss,action\n플릿,,A,replace\n");
        let mut o = choose(&cfg, &["story"]);
        o.reader = Some("r".into());
        let l = load(&o).unwrap();
        let gloss: Vec<_> = l.terms.iter().filter(|t| t.term == "플릿").map(|t| t.gloss.clone()).collect();
        assert_eq!(gloss, ["B"]);
    }

    #[test]
    fn registers() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["public", "engineering", "story"]);
        for id in ["public", "engineering"] {
            named_pack(&cfg, id, "register = true\nguide = \"g.md\"\n", &[("g.md", id)]);
        }
        named_pack(&cfg, "story", "guide = \"g.md\"\n", &[("g.md", "S")]);
        assert_eq!(load(&choose(&cfg, &["public", "story"])).unwrap().register.as_deref(), Some("public"));
        assert!(err(load(&choose(&cfg, &["public", "engineering"])))
            .contains("registers `public` and `engineering` are both chosen; choose one"));
        // The folder chooses public; the caller's engineering replaces it.
        let proj = cfg.parent().unwrap().join("proj");
        write(&proj.join(".silverplate.toml"), "chosen_packs = [\"public\"]\n");
        let mut o = choose(&cfg, &["engineering"]);
        o.project_dir = Some(proj.clone());
        let l = load(&o).unwrap();
        assert_eq!(l.register.as_deref(), Some("engineering"));
        assert!(!l.chosen.iter().any(|c| c.id == "public"));
        o.packs.clear();
        assert_eq!(load(&o).unwrap().register.as_deref(), Some("public"));
        write(&proj.join(".silverplate.toml"), "chosen_packs = [\"nope\"]\n");
        assert!(err(load(&o)).contains(".silverplate.toml: unknown pack `nope`"));
    }

    #[test]
    fn the_folders_chosen_packs_come_first() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["public", "engineering", "story"]);
        for id in ["public", "engineering"] {
            named_pack(&cfg, id, "register = true\nguide = \"g.md\"\n", &[("g.md", id)]);
        }
        named_pack(&cfg, "story", "guide = \"g.md\"\n", &[("g.md", "S")]);
        let proj = cfg.parent().unwrap().join("proj");
        write(
            &proj.join(".silverplate.toml"),
            "chosen_packs = [\"story\", \"public\"]\n",
        );
        let mut o = choose(&cfg, &["public", "story"]);
        o.project_dir = Some(proj.clone());
        let l = load(&o).unwrap();
        let ids: Vec<&str> = l.chosen.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["story", "public"]);
        assert_eq!(l.register.as_deref(), Some("public"));
        assert!(load(&opts(&cfg)).unwrap().register.is_none());

        // Two registers in the folder's file are its error, named with its path.
        write(
            &proj.join(".silverplate.toml"),
            "chosen_packs = [\"public\", \"engineering\"]\n",
        );
        o.packs.clear();
        assert_eq!(
            err(load(&o)),
            format!(
                "{}: registers `public` and `engineering` are both chosen; choose one",
                proj.join(".silverplate.toml").display()
            )
        );
    }

    #[test]
    fn register_outside_a_named_pack_is_an_error() {
        let (_t, cfg) = demo_config();
        let demo = join_rel(&cfg, "packs/demo/pack.toml");
        write(&demo, "name = \"demo\"\nlists = [\"terms.csv\"]\nregister = true\n");
        assert!(err(load(&opts(&cfg))).contains("register is read only in a pack chosen by name"));
        assert!(verify_config(&cfg).iter().any(|p| p.contains("register is read only")));
    }

    #[test]
    fn greeting_in_a_named_pack_warns() {
        let (_t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/pack.toml"),
            "name = \"demo\"\nlists = [\"terms.csv\"]\n",
        );
        with_named(&cfg, &["story"]);
        named_pack(
            &cfg,
            "story",
            "greeting = \"hi\"\nguide = \"g.md\"\n",
            &[("g.md", "S")],
        );
        let l = load(&choose(&cfg, &["story"])).unwrap();
        assert_eq!(l.greeting, None);
        assert_eq!(l.chosen.len(), 1);
        assert_eq!(l.warnings.len(), 1, "{:?}", l.warnings);
        assert!(
            l.warnings[0].ends_with("greeting and farewell are not read in a pack chosen by name"),
            "{:?}",
            l.warnings
        );
    }

    #[test]
    fn an_unknown_pack_lists_the_known_ids() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        named_pack(&cfg, "story", "guide = \"g.md\"\n", &[("g.md", "S")]);
        assert_eq!(
            err(load(&choose(&cfg, &["Story"]))),
            "unknown pack `Story`; packs chosen by name: story"
        );

        let (_t, cfg) = demo_config();
        assert_eq!(
            err(load(&choose(&cfg, &["Story"]))),
            format!(
                "unknown pack `Story`; no packs chosen by name in {}",
                cfg.join("config.toml").display()
            )
        );
    }

    #[test]
    fn named_packs_entries_are_checked() {
        let config = |cfg: &Path, named: &str| {
            write(
                &cfg.join("config.toml"),
                &format!("default_packs = [\"packs/demo\"]\nnamed_packs = {named}\n"),
            )
        };
        let (_t, cfg) = demo_config();
        config(&cfg, "[\"packs/Bad\"]");
        let e = err(load(&opts(&cfg)));
        assert!(
            e.contains(
                "config.toml: named_packs entry `packs/Bad` must end in an id of lowercase letters, digits, `-` or `_`"
            ),
            "{e}"
        );

        let (_t, cfg) = demo_config();
        config(&cfg, "[\"packs/story\", \"other/story\"]");
        let e = err(load(&opts(&cfg)));
        assert!(
            e.contains("config.toml: two named_packs entries have the id `story`"),
            "{e}"
        );

        let (_t, cfg) = demo_config();
        config(&cfg, "[\"packs/demo\"]");
        let e = err(load(&opts(&cfg)));
        assert!(
            e.contains("config.toml: `packs/demo` is in both default_packs and named_packs"),
            "{e}"
        );
    }

    #[test]
    fn a_pack_and_a_reader_may_share_an_id() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        named_pack(&cfg, "story", "guide = \"g.md\"\n", &[("g.md", "PACK")]);
        reader(
            &cfg,
            "story",
            "name = \"story\"\nlists = [\"terms.csv\"]\nguide = \"r.md\"\n",
            DEMO_CSV,
        );
        write(&join_rel(&cfg, "readers/story/r.md"), "READER");

        let l = load(&choose(&cfg, &["story"])).unwrap();
        assert_eq!(l.chosen[0].text, "PACK");
        assert!(l.reader.is_none());
        assert!(!l.guides.iter().any(|g| g == "READER"));

        let mut o = opts(&cfg);
        o.reader = Some("story".into());
        let l = load(&o).unwrap();
        assert!(l.chosen.is_empty());
        assert!(l.guides.iter().any(|g| g == "READER"));
    }

    #[test]
    fn verify_reports_a_named_pack_that_leaves_the_folder() {
        let (_t, cfg) = demo_config();
        write(
            &cfg.join("config.toml"),
            "default_packs = [\"packs/demo\"]\nnamed_packs = [\"../x\"]\n",
        );
        let p = verify_config(&cfg);
        assert!(
            p.iter().any(|m| m
                .contains("config.toml: `named_packs` must be a relative path inside the folder")
                && m.contains("../x")),
            "{p:?}"
        );

        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        named_pack(&cfg, "story", "guide = \"../../g.md\"\n", &[]);
        let p = verify_config(&cfg);
        assert!(
            p.iter().any(|m| m.contains(&native(
                "packs/story/pack.toml: `guide` must be a relative path inside the folder"
            ))),
            "{p:?}"
        );
    }

    #[test]
    fn verify_loads_each_named_pack() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        named_pack(&cfg, "story", "guide = \"g.md\"\n", &[]);
        let p = verify_config(&cfg);
        assert!(p.iter().any(|m| m.contains(&native("packs/story/g.md"))), "{p:?}");

        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        write(
            &join_rel(&cfg, "packs/story/pack.toml"),
            "name = \"story\"\nlists = [\"terms.csv\"]\n",
        );
        write(&join_rel(&cfg, "packs/story/terms.csv"), DEMO_CSV);
        assert_eq!(verify_config(&cfg), Vec::<String>::new());

        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        named_pack(&cfg, "story", "guide = \"g.md\"\n", &[("g.md", "S")]);
        assert_eq!(verify_config(&cfg), Vec::<String>::new());
    }

    #[test]
    fn verify_reports_named_packs_config_errors() {
        let (_t, cfg) = demo_config();
        write(
            &cfg.join("config.toml"),
            "default_packs = [\"packs/demo\"]\nnamed_packs = [\"packs/story\", \"other/story\"]\n",
        );
        let p = verify_config(&cfg);
        assert!(
            p.iter()
                .any(|m| m.contains("two named_packs entries have the id `story`")),
            "{p:?}"
        );
    }

    #[test]
    fn a_named_pack_with_a_missing_folder_fails_only_when_chosen() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story", "other"]);
        named_pack(&cfg, "story", "guide = \"g.md\"\n", &[("g.md", "S")]);
        let listed = named_packs(&cfg).unwrap();
        let ids: Vec<&str> = listed.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["story", "other"]);
        assert_eq!(listed[1].name, "other");
        assert_eq!(load(&choose(&cfg, &["story"])).unwrap().chosen.len(), 1);
        let e = err(load(&choose(&cfg, &["other"])));
        assert!(e.contains(&native("packs/other: pack folder not found")), "{e}");
        let p = verify_config(&cfg);
        assert!(
            p.iter()
                .any(|m| m.contains(&native("packs/other: pack folder not found"))),
            "{p:?}"
        );
    }

    #[test]
    fn a_chosen_pack_whose_text_is_blank_warns() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        named_pack(&cfg, "story", "guide = \"g.md\"\n", &[("g.md", " \n\n")]);
        let l = load(&choose(&cfg, &["story"])).unwrap();
        assert!(l.chosen.is_empty(), "{:?}", l.chosen);
        assert_eq!(
            l.warnings,
            vec!["pack `story` has no guidance for management readers".to_string()]
        );

        // A blank part is left out of the text; the rest stays.
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        named_pack(
            &cfg,
            "story",
            "guide = \"g.md\"\nmanagement_guide = \"m.md\"\n",
            &[("g.md", "\n"), ("m.md", "M")],
        );
        assert_eq!(load(&choose(&cfg, &["story"])).unwrap().chosen[0].text, "M");
    }

    #[test]
    fn named_packs_work_with_empty_default_packs() {
        let (_t, cfg) = demo_config();
        write(
            &cfg.join("config.toml"),
            "default_packs = []\nnamed_packs = [\"packs/story\"]\n",
        );
        named_pack(&cfg, "story", "guide = \"g.md\"\n", &[("g.md", "S")]);
        let l = load(&choose(&cfg, &["story"])).unwrap();
        assert_eq!(l.chosen.len(), 1);
        assert!(
            l.warnings
                .iter()
                .any(|w| w.contains("default_packs is empty")),
            "{:?}",
            l.warnings
        );
    }

    // ---- language ----------------------------------------------------------------

    #[test]
    fn a_pack_in_the_other_language_is_left_out() {
        let (_t, cfg) = demo_config();
        write(&join_rel(&cfg, "packs/demo/pack.toml"), "name = \"demo\"\nlists = [\"terms.csv\"]\nlanguage = \"ko\"\n");
        write(&cfg.join("config.toml"), "default_packs = [\"packs/demo\", \"packs/en\"]\n");
        write(&join_rel(&cfg, "packs/en/pack.toml"), "name = \"en\"\nlists = [\"t.csv\"]\nlanguage = \"en\"\n");
        write(&join_rel(&cfg, "packs/en/t.csv"), "term,regex,gloss,action\nutilize,,use,replace\n");
        let terms = |lang| {
            let mut o = opts(&cfg);
            o.language = lang;
            load(&o).unwrap().terms.iter().map(|t| t.term.clone()).collect::<Vec<_>>()
        };
        assert!(terms(Some(Language::English)) == ["utilize"]);
        assert!(terms(Some(Language::Korean)).contains(&"플릿".to_string()) && !terms(Some(Language::Korean)).contains(&"utilize".to_string()));
        assert!(terms(None).contains(&"utilize".to_string()) && terms(None).contains(&"플릿".to_string()));
    }

    #[test]
    fn a_chosen_pack_in_the_other_language_warns_only_when_the_caller_chose_it() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["public"]);
        named_pack(&cfg, "public", "register = true\nlanguage = \"ko\"\nguide = \"g.md\"\n", &[("g.md", "P")]);
        let mut o = choose(&cfg, &["public"]);
        o.language = Some(Language::English);
        let l = load(&o).unwrap();
        assert!(l.chosen.is_empty() && l.register.is_none());
        assert!(l.warnings.iter().any(|w| w == "pack `public` is for Korean documents and this document is English; its rows and guidance were not used"), "{:?}", l.warnings);
        let proj = cfg.parent().unwrap().join("proj");
        write(&proj.join(".silverplate.toml"), "chosen_packs = [\"public\"]\n");
        o.packs.clear();
        o.project_dir = Some(proj);
        assert!(load(&o).unwrap().warnings.is_empty());
    }

    #[test]
    fn a_reader_in_the_other_language_keeps_its_audience() {
        let (_t, cfg) = demo_config();
        // `reader` writes its list as `terms.csv`.
        reader(&cfg, "eng", "name = \"eng\"\nlists = [\"terms.csv\"]\naudience = \"engineer\"\nlanguage = \"ko\"\n",
               "term,regex,gloss,action\n웨이퍼,,기판,replace\n");
        let mut o = opts(&cfg);
        o.reader = Some("eng".into());
        o.language = Some(Language::English);
        let l = load(&o).unwrap();
        assert_eq!(l.audience, Audience::Engineer);
        assert!(!l.terms.iter().any(|t| t.term == "웨이퍼"));
    }

    #[test]
    fn a_pack_serves_its_own_language_or_both() {
        use Language::{English, Korean};
        assert_eq!(other_language(Some(Korean), Some(English)), Some((Korean, English)));
        for (pack, document) in [
            (Some(Korean), Some(Korean)),
            (None, Some(English)),
            (Some(Korean), None),
            (None, None),
        ] {
            assert_eq!(other_language(pack, document), None, "{pack:?} {document:?}");
        }
    }

    #[test]
    fn language_values_and_the_folder_choice() {
        let (_t, cfg) = demo_config();
        write(&join_rel(&cfg, "packs/demo/pack.toml"), "name = \"demo\"\nlists = [\"terms.csv\"]\nlanguage = \"fr\"\n");
        assert!(err(load(&opts(&cfg))).contains("language must be ko or en"));
        let proj = cfg.parent().unwrap().join("proj");
        write(&proj.join(".silverplate.toml"), "language = \"en\"\nchosen_packs = [\"public\"]\n");
        let c = project_choices(&proj).unwrap();
        assert_eq!((c.language, c.chosen_packs), (Some(Language::English), vec!["public".to_string()]));
        let korean = "모델 결과를 확인했다.";
        assert_eq!(resolve_language(None, Some(&proj), korean, Format::Markdown).unwrap(), Language::English);
        assert_eq!(resolve_language(Some(Language::Korean), Some(&proj), korean, Format::Markdown).unwrap(), Language::Korean);
        assert_eq!(resolve_language(None, None, korean, Format::Markdown).unwrap(), Language::Korean);
        assert_eq!(guide_language(None, None).unwrap(), Language::Korean);
        assert_eq!(guide_language(None, Some(&proj)).unwrap(), Language::English);
    }

    #[test]
    fn a_bad_language_value_is_an_error_everywhere_it_is_read() {
        // A pack left out for language still has its value checked.
        let (_t, cfg) = demo_config();
        write(&join_rel(&cfg, "packs/demo/pack.toml"), "name = \"demo\"\nlists = [\"terms.csv\"]\nlanguage = \"fr\"\n");
        let mut o = opts(&cfg);
        o.language = Some(Language::English);
        assert_eq!(
            err(load(&o)),
            format!("{}: language must be ko or en", join_rel(&cfg, "packs/demo/pack.toml").display())
        );

        // The project file: loading and `project_choices` both refuse it.
        let (_t, cfg) = demo_config();
        let proj = cfg.parent().unwrap().join("proj");
        let file = proj.join(".silverplate.toml");
        write(&file, "language = \"kr\"\n");
        let mut o = opts(&cfg);
        o.project_dir = Some(proj.clone());
        let want = format!("{}: language must be ko or en", file.display());
        assert_eq!(err(load(&o)), want);
        assert_eq!(project_choices(&proj).unwrap_err().0, want);
        let language_error = resolve_language(None, Some(&proj), "x", Format::Markdown).unwrap_err();
        assert_eq!(language_error, LanguageError::Project(want.clone()));
        // The input's name goes only before an error in the text, not in the project file.
        assert_eq!(language_error.named("a.md"), want);
        let bad_json = resolve_language(None, None, "{", Format::Json).unwrap_err();
        assert!(bad_json.named("a.json").starts_with("a.json: "), "{bad_json}");
        assert_eq!(guide_language(None, Some(&proj)).unwrap_err().0, want);
        // No project file is the default.
        let empty = cfg.parent().unwrap().join("empty");
        assert_eq!(project_choices(&empty).unwrap(), ProjectChoices::default());

        // `packs verify` finds it in a named pack and in a reader.
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["story"]);
        named_pack(&cfg, "story", "language = \"EN\"\nguide = \"g.md\"\n", &[("g.md", "S")]);
        reader(&cfg, "r", "name = \"r\"\nlists = [\"terms.csv\"]\nlanguage = \"\"\n", DEMO_CSV);
        let p = verify_config(&cfg);
        assert!(p.iter().any(|m| m.ends_with(&native("packs/story/pack.toml: language must be ko or en"))), "{p:?}");
        assert!(p.iter().any(|m| m.ends_with(&native("readers/r/pack.toml: language must be ko or en"))), "{p:?}");
    }

    #[test]
    fn named_packs_carry_their_language() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["ko", "en", "both", "bad"]);
        named_pack(&cfg, "ko", "language = \"ko\"\n", &[]);
        named_pack(&cfg, "en", "language = \"en\"\n", &[]);
        named_pack(&cfg, "both", "", &[]);
        named_pack(&cfg, "bad", "language = \"fr\"\n", &[]);
        let langs: Vec<Option<Language>> = named_packs(&cfg).unwrap().iter().map(|p| p.language).collect();
        assert_eq!(langs, [Some(Language::Korean), Some(Language::English), None, None]);
    }

    #[test]
    fn a_register_in_the_other_language_is_not_in_effect() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["public", "story"]);
        for (id, extra, gloss) in [("public", "register = true\nlanguage = \"ko\"\n", "P"), ("story", "", "S")] {
            write(
                &cfg.join("packs").join(id).join("pack.toml"),
                &format!("name = \"{id}\"\nlists = [\"t.csv\"]\nguide = \"g.md\"\n{extra}"),
            );
            write(
                &cfg.join("packs").join(id).join("t.csv"),
                &format!("term,regex,gloss,action\n플릿,,{gloss},replace\n"),
            );
            write(&cfg.join("packs").join(id).join("g.md"), id);
        }
        let mut o = choose(&cfg, &["public", "story"]);
        let gloss = |l: &Loaded| -> Vec<String> {
            l.terms.iter().filter(|t| t.term == "플릿").map(|t| t.gloss.clone()).collect()
        };
        o.language = Some(Language::Korean);
        let l = load(&o).unwrap();
        assert_eq!((gloss(&l), l.register.as_deref(), l.language), (vec!["P".to_string()], Some("public"), Some(Language::Korean)));
        o.language = Some(Language::English);
        let l = load(&o).unwrap();
        assert_eq!((gloss(&l), l.register.as_deref(), l.language), (vec!["S".to_string()], None, Some(Language::English)));
        let ids: Vec<&str> = l.chosen.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["story"]);
        // The pack with no language loads for both, and nothing loads differently with none.
        o.language = None;
        assert_eq!(load(&o).unwrap().register.as_deref(), Some("public"));
    }

    #[test]
    fn a_folder_may_choose_one_register_for_each_language() {
        let (_t, cfg) = demo_config();
        with_named(&cfg, &["public", "public-en", "plain-en"]);
        named_pack(&cfg, "public", "register = true\nlanguage = \"ko\"\nguide = \"g.md\"\n", &[("g.md", "KO")]);
        named_pack(&cfg, "public-en", "register = true\nlanguage = \"en\"\nguide = \"g.md\"\n", &[("g.md", "EN")]);
        named_pack(&cfg, "plain-en", "register = true\nlanguage = \"en\"\nguide = \"g.md\"\n", &[("g.md", "PLAIN")]);
        let proj = cfg.parent().unwrap().join("proj");
        write(&proj.join(".silverplate.toml"), "chosen_packs = [\"public\", \"public-en\"]\n");
        let mut o = opts(&cfg);
        o.project_dir = Some(proj.clone());
        let in_effect = |o: &ListOptions| {
            let l = load(o).unwrap();
            let ids: Vec<String> = l.chosen.iter().map(|c| c.id.clone()).collect();
            (l.register, ids, l.warnings)
        };
        o.language = Some(Language::Korean);
        assert_eq!(in_effect(&o), (Some("public".to_string()), vec!["public".to_string()], vec![]));
        o.language = Some(Language::English);
        assert_eq!(in_effect(&o), (Some("public-en".to_string()), vec!["public-en".to_string()], vec![]));
        // With no language every register counts, as before.
        o.language = None;
        assert!(err(load(&o)).contains("registers `public` and `public-en` are both chosen; choose one"));

        // The caller's register replaces the folder's in its own language only.
        o.packs = vec!["plain-en".to_string()];
        o.language = Some(Language::English);
        assert_eq!(in_effect(&o), (Some("plain-en".to_string()), vec!["plain-en".to_string()], vec![]));
        o.language = Some(Language::Korean);
        let (register, ids, warnings) = in_effect(&o);
        assert_eq!((register, ids), (Some("public".to_string()), vec!["public".to_string()]));
        assert_eq!(warnings, ["pack `plain-en` is for English documents and this document is Korean; its rows and guidance were not used"]);

        // The caller too may choose one register for each language.
        o.project_dir = None;
        o.packs = vec!["public".to_string(), "plain-en".to_string()];
        assert_eq!(in_effect(&o).0.as_deref(), Some("public"));
        o.language = None;
        assert!(err(load(&o)).contains("registers `public` and `plain-en` are both chosen; choose one"));
    }

    const PERSONAL_HEAD: &str = "term,regex,gloss,action,source\n";
    const JAE: &str = "재다 (계산·측정)";

    /// A config whose default pack holds the row `재다 (계산·측정)`.
    fn jae_config() -> (TempDir, PathBuf) {
        let (t, cfg) = demo_config();
        write(
            &join_rel(&cfg, "packs/demo/terms.csv"),
            &format!("term,regex,gloss,action\n{JAE},재(?:다|어|고|는),측정하다,replace\n"),
        );
        (t, cfg)
    }

    fn personal(cfg: &Path) -> ListOptions {
        let mut o = opts(cfg);
        o.personal_dir = Some(cfg.join("personal"));
        o
    }

    fn found(l: &Loaded, text: &str) -> Vec<(String, String)> {
        silverplate_core::check(text, silverplate_core::Format::Markdown, &l.terms)
            .unwrap()
            .into_iter()
            .map(|f| (f.term, f.gloss))
            .collect()
    }

    #[test]
    fn a_personal_row_takes_over_the_row_it_names() {
        let (_t, cfg) = jae_config();
        write(
            &join_rel(&cfg, "personal/terms.csv"),
            &format!("{PERSONAL_HEAD}{JAE},,계측하다,replace,Ann 2026-12-02\n"),
        );
        let l = load(&personal(&cfg)).unwrap();
        assert_eq!(
            found(&l, "길이를 재고 기록한다."),
            [(JAE.to_string(), "계측하다".to_string())]
        );
        assert_eq!(l.origin(JAE), Some("personal"));
    }

    #[test]
    fn a_personal_keep_row_removes_the_row_for_its_scope() {
        let (_t, cfg) = jae_config();
        reader(&cfg, "r", "name = \"r\"\nlists = [\"terms.csv\"]\n", DEMO_CSV);
        write(
            &join_rel(&cfg, "personal/readers/r.csv"),
            &format!("{PERSONAL_HEAD}{JAE},,,keep,Ann 2026-12-02\n"),
        );
        let mut o = personal(&cfg);
        o.reader = Some("r".into());
        let l = load(&o).unwrap();
        assert!(found(&l, "길이를 재고 기록한다.").is_empty());
        let l = load(&personal(&cfg)).unwrap();
        assert_eq!(found(&l, "길이를 재고 기록한다.").len(), 1);
    }

    #[test]
    fn a_new_personal_word_matches_literally() {
        let (_t, cfg) = jae_config();
        write(
            &join_rel(&cfg, "personal/terms.csv"),
            &format!("{PERSONAL_HEAD}활용하다,,쓰다,replace,Ann 2026-12-02\n"),
        );
        let l = load(&personal(&cfg)).unwrap();
        assert_eq!(
            found(&l, "도구를 활용하다"),
            [("활용하다".to_string(), "쓰다".to_string())]
        );
    }

    #[test]
    fn personal_rows_load_only_with_the_default_packs() {
        let (t, cfg) = jae_config();
        write(
            &join_rel(&cfg, "personal/terms.csv"),
            &format!("{PERSONAL_HEAD}활용하다,,쓰다,replace,Ann 2026-12-02\n"),
        );
        let mut o = personal(&cfg);
        o.default_packs = false;
        assert_eq!(load(&o).unwrap().terms.len(), 0);

        let proj = t.path().join("proj");
        write(&proj.join(".silverplate.toml"), "default_packs = false\n");
        let mut o = personal(&cfg);
        o.project_dir = Some(proj);
        assert_eq!(load(&o).unwrap().terms.len(), 0);
    }

    #[test]
    fn personal_rows_come_from_the_given_dir_not_the_packs_copy() {
        let (t, cfg) = jae_config();
        write(
            &join_rel(t.path(), "elsewhere/terms.csv"),
            &format!("{PERSONAL_HEAD}활용하다,,쓰다,replace,Ann 2026-12-02\n"),
        );
        let mut o = opts(&cfg);
        o.personal_dir = Some(t.path().join("elsewhere"));
        let l = load(&o).unwrap();
        assert_eq!(l.origin("활용하다"), Some("personal"));
    }

    #[test]
    fn main_terms_are_the_rows_before_the_personal_ones() {
        let (_t, cfg) = jae_config();
        // No personal file, or one without rows: no copy.
        assert!(load(&personal(&cfg)).unwrap().main_terms.is_none());
        write(&join_rel(&cfg, "personal/terms.csv"), PERSONAL_HEAD);
        assert!(load(&personal(&cfg)).unwrap().main_terms.is_none());
        write(
            &join_rel(&cfg, "personal/terms.csv"),
            &format!("{PERSONAL_HEAD}{JAE},,계측하다,replace,Ann 2026-12-02\n"),
        );
        let l = load(&personal(&cfg)).unwrap();
        let glosses = |terms: &TermList| -> Vec<String> {
            terms.iter().map(|t| t.gloss.clone()).collect()
        };
        assert_eq!(glosses(l.main_terms.as_ref().unwrap()), ["측정하다"]);
        assert_eq!(glosses(&l.terms), ["계측하다"]);
        // A reader's personal file alone keeps the copy too.
        fs::remove_file(join_rel(&cfg, "personal/terms.csv")).unwrap();
        reader(&cfg, "r", "name = \"r\"\nlists = [\"terms.csv\"]\n", DEMO_CSV);
        write(
            &join_rel(&cfg, "personal/readers/r.csv"),
            &format!("{PERSONAL_HEAD}{JAE},,,keep,Ann 2026-12-02\n"),
        );
        let mut o = personal(&cfg);
        o.reader = Some("r".into());
        let l = load(&o).unwrap();
        let action = |terms: &TermList| terms.iter().find(|t| t.term == JAE).unwrap().action;
        assert_eq!(action(l.main_terms.as_ref().unwrap()), Action::Replace);
        assert_eq!(action(&l.terms), Action::Keep);
    }

    #[test]
    fn a_malformed_personal_file_is_an_error_naming_it() {
        let (_t, cfg) = jae_config();
        write(
            &join_rel(&cfg, "personal/terms.csv"),
            &format!("{PERSONAL_HEAD}{JAE},,계측하다,maybe,Ann 2026-12-02\n"),
        );
        let e = err(load(&personal(&cfg)));
        assert!(e.contains(&native("personal/terms.csv")), "{e}");
    }
}
