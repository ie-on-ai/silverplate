//! `silverplate voice scan`: read-only scan of past writing for preferred-vs-substitute swaps.

use std::io::Write;
use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};
use silverplate_core::{Format, Language};

use crate::check::decode;
use crate::folders::{self, Folders};
use crate::paths::{display_path, suffix};
use crate::voice::{self, DraftInput, ScanOptions};

#[derive(Args)]
pub struct VoiceArgs {
    #[command(subcommand)]
    command: VoiceCommand,
}

#[derive(Subcommand)]
enum VoiceCommand {
    /// Scan files or folders for words you consistently prefer over common substitutes.
    Scan(ScanArgs),
}

#[derive(Clone, Copy, ValueEnum)]
enum LangArg {
    Ko,
    En,
}

#[derive(Args)]
struct ScanArgs {
    /// Files or folders of your past writing.
    #[arg(required = true, value_name = "PATH")]
    paths: Vec<PathBuf>,

    /// Restrict the scan to Korean (`ko`) or English (`en`).
    #[arg(long, value_enum)]
    language: Option<LangArg>,

    /// Override the minimum number of documents where the preferred word must appear.
    #[arg(long, value_name = "N")]
    min_docs: Option<usize>,

    /// Use this cluster CSV file instead of `<lists_dir>/voice/{ko,en}.csv`.
    #[arg(long, value_name = "FILE")]
    clusters: Option<PathBuf>,

    /// Read word lists and `voice/` clusters from this lists folder.
    #[arg(long, value_name = "DIR")]
    lists_dir: Option<PathBuf>,

    /// Highlight proposals that match this current draft.
    #[arg(long, value_name = "FILE")]
    draft: Option<PathBuf>,

    /// Personal pack id to check `kept` / `already_added` status against.
    #[arg(long, value_name = "ID")]
    pack: Option<String>,

    /// Print the scan result as JSON.
    #[arg(long)]
    json: bool,
}

pub struct Io<'a> {
    pub config_dir: PathBuf,
    pub stdout: &'a mut dyn Write,
    pub stderr: &'a mut dyn Write,
}

/// Exit code: 0 done, 2 an error.
pub fn run(args: &VoiceArgs, io: &mut Io) -> i32 {
    let result = match &args.command {
        VoiceCommand::Scan(a) => scan(a, io),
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

fn scan(args: &ScanArgs, io: &mut Io) -> Result<(), String> {
    let folders = match &args.lists_dir {
        Some(dir) => {
            folders::check_lists_dir(dir)?;
            Folders::with_lists(io.config_dir.clone(), dir.clone())
        }
        None => Folders::local(io.config_dir.clone()),
    };
    let draft = match &args.draft {
        Some(file) => {
            let arg = file.to_string_lossy();
            let name = display_path(&arg);
            let meta = std::fs::metadata(file).map_err(|e| format!("{name}: {e}"))?;
            if meta.len() > voice::MAX_INPUT as u64 {
                return Err(format!("{name}: larger than 2 MB ({} bytes)", meta.len()));
            }
            let bytes = std::fs::read(file).map_err(|e| format!("{name}: {e}"))?;
            let text = decode(&name, bytes)?;
            let format = Format::from_suffix(&suffix(&arg));
            Some(DraftInput { text, format })
        }
        None => None,
    };
    let language = args.language.map(|l| match l {
        LangArg::Ko => Language::Korean,
        LangArg::En => Language::English,
    });
    let res = voice::scan(&ScanOptions {
        paths: args.paths.clone(),
        language,
        min_docs: args.min_docs,
        clusters_file: args.clusters.clone(),
        draft,
        pack: args.pack.clone(),
        folders,
    })?;
    if args.json {
        let json = serde_json::to_string_pretty(&res).map_err(|e| e.to_string())?;
        let _ = writeln!(io.stdout, "{json}");
    } else {
        let _ = writeln!(io.stdout, "{}", voice::format_text(&res));
    }
    Ok(())
}
