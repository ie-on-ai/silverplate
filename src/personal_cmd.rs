//! `silverplate personal`: add, list and remove the user's own rows, with a preview.

use std::io::Write;
use std::path::{Path, PathBuf};

use clap::{ArgGroup, Args, Subcommand};
use silverplate_core::Format;

use crate::check::decode;
use crate::folders::Folders;
use crate::lists;
use crate::paths::{display_path, suffix};
use crate::personal::{self, PersonalKind, PersonalRow, PersonalScope};
use crate::record;

#[derive(Args)]
pub struct PersonalArgs {
    #[command(subcommand)]
    command: PersonalCommand,
}

#[derive(Subcommand)]
enum PersonalCommand {
    /// Add a row of your own; it applies to the next check.
    Add(AddArgs),
    /// Show your rows.
    List(ListArgs),
    /// Remove a row of your own.
    Remove(RemoveArgs),
}

#[derive(Args)]
#[command(
    group(ArgGroup::new("kind").required(true).args(["keep", "replacement", "explain"])),
    group(ArgGroup::new("scope").required(true).args(["reader", "all", "pack"]))
)]
struct AddArgs {
    /// The term, as the finding names it.
    #[arg(value_name = "TERM")]
    term: String,

    /// Regular expression matching inflected forms of the term.
    #[arg(long, value_name = "PATTERN")]
    regex: Option<String>,

    /// The word is fine: stop flagging it.
    #[arg(long)]
    keep: bool,

    /// Say this instead.
    #[arg(long = "use", value_name = "WORDS")]
    replacement: Option<String>,

    /// Ask to explain the word at its first use.
    #[arg(long)]
    explain: bool,

    /// The row is for this reader only.
    #[arg(long, value_name = "ID")]
    reader: Option<String>,

    /// The row is for all writing.
    #[arg(long)]
    all: bool,

    /// The row is for this personal pack (created on its first row).
    #[arg(long, value_name = "ID")]
    pack: Option<String>,

    /// Display name when creating a new personal pack with `--pack`.
    #[arg(long, value_name = "NAME")]
    pack_name: Option<String>,

    /// Who adds the row (kept in its `source`).
    #[arg(long, value_name = "NAME", default_value = "personal")]
    by: String,

    /// The sentence the row answers; kept in the local record only.
    #[arg(long, value_name = "TEXT")]
    sentence: Option<String>,

    /// The document the sentence is from: the name a check was recorded under, else a file.
    #[arg(long, value_name = "FILE_OR_NAME")]
    document: Option<String>,

    /// Show what the row would change in FILE and write nothing.
    #[arg(long, value_name = "FILE")]
    preview: Option<PathBuf>,
}

#[derive(Args)]
struct ListArgs {
    /// Show only this reader's rows.
    #[arg(long, value_name = "ID", conflicts_with = "pack")]
    reader: Option<String>,

    /// Show only this personal pack's rows.
    #[arg(long, value_name = "ID")]
    pack: Option<String>,
}

#[derive(Args)]
#[command(group(ArgGroup::new("scope").required(true).args(["reader", "all", "pack"])))]
struct RemoveArgs {
    #[arg(value_name = "TERM")]
    term: String,

    /// The row is for this reader only.
    #[arg(long, value_name = "ID")]
    reader: Option<String>,

    /// The row is for all writing.
    #[arg(long)]
    all: bool,

    /// The row is for this personal pack.
    #[arg(long, value_name = "ID")]
    pack: Option<String>,
}

/// Everything `run` touches outside itself.
pub struct Io<'a> {
    pub cwd: PathBuf,
    pub config_dir: PathBuf,
    /// Where the record is kept.
    pub state_dir: PathBuf,
    pub stdout: &'a mut dyn Write,
    pub stderr: &'a mut dyn Write,
}

/// Exit code: 0 done, 2 an error.
pub fn run(args: &PersonalArgs, io: &mut Io) -> i32 {
    let result = match &args.command {
        PersonalCommand::Add(a) => add(a, io),
        PersonalCommand::List(a) => list(a, io),
        PersonalCommand::Remove(a) => remove(a, io),
    };
    let code = match result {
        Ok(()) => 0,
        Err(message) => {
            let _ = writeln!(io.stderr, "silverplate: {message}");
            2
        }
    };
    let _ = io.stdout.flush();
    code
}

fn scope_of(reader: &Option<String>, pack: &Option<String>) -> PersonalScope {
    match (reader, pack) {
        (Some(id), _) => PersonalScope::Reader(id.clone()),
        (_, Some(id)) => PersonalScope::Pack(id.clone()),
        (None, None) => PersonalScope::All,
    }
}

fn check_own_pack(id: &str, folders: &Folders) -> Result<(), String> {
    let known = lists::own_packs(&folders.own_packs_dir()).map_err(|e| e.to_string())?;
    if known.iter().any(|p| p.id == id) {
        return Ok(());
    }
    Err(if known.is_empty() {
        format!("unknown personal pack `{id}`; no personal packs exist yet")
    } else {
        let ids: Vec<&str> = known.iter().map(|p| p.id.as_str()).collect();
        format!("unknown personal pack `{id}`; known packs: {}", ids.join(", "))
    })
}

fn personal_dir(io: &Io) -> PathBuf {
    io.config_dir.join("personal")
}

fn add(args: &AddArgs, io: &mut Io) -> Result<(), String> {
    let folders = Folders::local(io.config_dir.clone());
    let scope = scope_of(&args.reader, &args.pack);
    match &scope {
        PersonalScope::Reader(id) => {
            if args.pack_name.is_some() {
                return Err("--pack-name goes with --pack: give the pack id too".to_string());
            }
            personal::check_reader(id, &folders)?;
        }
        PersonalScope::All => {
            if args.pack_name.is_some() {
                return Err("--pack-name goes with --pack: give the pack id too".to_string());
            }
        }
        PersonalScope::Pack(id) => {
            personal::pack_for_new_row(id, args.pack_name.as_deref(), &folders)?;
        }
    }
    let kind = match (&args.replacement, args.explain) {
        (Some(words), _) => PersonalKind::Replace(words.clone()),
        (None, true) => PersonalKind::Explain,
        (None, false) => PersonalKind::Keep,
    };
    let row = PersonalRow {
        term: personal::normalize_term(&args.term)?,
        regex: personal::normalize_regex(args.regex.as_deref())?,
        kind,
        scope,
        source: personal::source(&args.by),
    };
    personal::check_row(&row)?;
    if let Some(file) = &args.preview {
        return preview(&row, file, io);
    }
    let doc = args
        .document
        .as_deref()
        .map(|d| personal::document_key(d, &io.state_dir));
    let entry = personal::add_entry(&row, doc, args.sentence.clone());
    let (added, failed) = record::record_row_change(&io.state_dir, record::enabled(), &entry, || {
        personal::add(&personal_dir(io), &io.state_dir, &row, args.pack_name.as_deref())
    });
    let added = added?;
    let _ = writeln!(io.stdout, "{}", personal::added_message(&row, &added));
    say_record_failure(io, failed, "added");
    Ok(())
}

/// A record that could not be written is said, never an error: the row change is what matters.
fn say_record_failure(io: &mut Io, failed: Option<String>, did: &str) {
    if let Some(e) = failed {
        let _ = writeln!(
            io.stderr,
            "silverplate: record: {e}; the row was still {did}"
        );
    }
}

fn preview(row: &PersonalRow, file: &Path, io: &mut Io) -> Result<(), String> {
    let arg = file.to_string_lossy();
    let name = display_path(&arg);
    let bytes = std::fs::read(file).map_err(|e| format!("{name}: {e}"))?;
    let text = decode(&name, bytes)?;
    let format = Format::from_suffix(&suffix(&arg));
    let language = lists::resolve_language(None, Some(&io.cwd), &text, format)
        .map_err(|e| e.named(&name).to_string())?;
    let p = personal::preview(
        &Folders::local(io.config_dir.clone()),
        row,
        &text,
        format,
        language,
        Some(io.cwd.clone()),
        &[],
    )?;
    let message = personal::preview_message(row, &name, &p);
    let _ = writeln!(io.stdout, "{message}");
    Ok(())
}

fn list(args: &ListArgs, io: &mut Io) -> Result<(), String> {
    let dir = personal_dir(io);
    let folders = Folders::local(io.config_dir.clone());
    let mut rows = personal::list(&dir)?;
    if let Some(id) = &args.reader {
        personal::check_reader(id, &folders)?;
        let scope = PersonalScope::Reader(id.clone());
        rows.retain(|r| r.scope == scope);
    } else if let Some(id) = &args.pack {
        check_own_pack(id, &folders)?;
        let scope = PersonalScope::Pack(id.clone());
        rows.retain(|r| r.scope == scope);
    }
    if rows.is_empty() {
        let _ = writeln!(io.stdout, "{}", personal::none_yet(&dir));
    }
    for row in rows {
        let _ = writeln!(io.stdout, "{}", personal::listing(&row));
    }
    Ok(())
}

fn remove(args: &RemoveArgs, io: &mut Io) -> Result<(), String> {
    let scope = scope_of(&args.reader, &args.pack);
    if let PersonalScope::Pack(id) = &scope {
        check_own_pack(id, &Folders::local(io.config_dir.clone()))?;
    }
    let term = personal::normalize_term(&args.term)?;
    let entry = personal::remove_entry(&term, &scope);
    let (removed, failed) = record::record_row_change(&io.state_dir, record::enabled(), &entry, || {
        personal::remove(&personal_dir(io), &io.state_dir, &term, &scope)
    });
    let removed = removed?;
    let _ = writeln!(io.stdout, "removed from {}: {term}", removed.path.display());
    if let (true, PersonalScope::Pack(id)) = (removed.pack_removed, &scope) {
        let _ = writeln!(io.stdout, "removed pack {id} (that was its last row)");
    }
    say_record_failure(io, failed, "removed");
    Ok(())
}
