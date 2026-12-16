//! `silverplate packs`: the local copy of the packs project, by hand.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Args, Subcommand};

use crate::lists::verify_config;
use crate::remote;
use crate::remote::config::{self, format_date, Mode, RemoteConfig};
use crate::remote::store::{Copy, ImportOutcome, Store};
use crate::remote::sync::{relative, Outcome};

/// Characters of a commit id shown in a message.
const SHORT: usize = 8;
const NOT_CONFIGURED: &str = "no packs repo configured (SILVERPLATE_PACKS_URL)";
const SYNC_IN_COPY_ONLY: &str =
    "packs sync is not available on this PC (copy-only mode; use silverplate packs import)";

#[derive(Args)]
pub struct PacksArgs {
    #[command(subcommand)]
    command: PacksCommand,
}

#[derive(Subcommand)]
enum PacksCommand {
    /// Ask GitLab now and fetch the newest lists.
    Sync,
    /// Check a packs-repo checkout the way a new commit is checked before it is used.
    Verify {
        /// The checkout's top folder (the one with `config.toml`).
        #[arg(value_name = "DIR")]
        dir: PathBuf,
    },
    /// Copy the lists in use into an empty folder, for a PC that cannot reach GitLab.
    Export {
        /// A folder that does not exist yet, or is empty.
        #[arg(value_name = "OUT")]
        out: PathBuf,
    },
    /// Use an exported folder as the lists, unless the copy here is newer.
    Import {
        /// A folder made by `silverplate packs export`.
        #[arg(value_name = "DIR")]
        dir: PathBuf,
    },
    /// Show the packs repo and the copy in use.
    Status,
}

/// Everything `run` touches outside itself.
pub struct Io<'a> {
    /// Reads one environment variable.
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub stdout: &'a mut dyn Write,
    pub stderr: &'a mut dyn Write,
}

/// Exit code: 0 done, 1 `verify` found problems, 2 an error.
pub fn run(args: &PacksArgs, io: &mut Io) -> i32 {
    let result = match &args.command {
        PacksCommand::Sync => sync(io),
        PacksCommand::Verify { dir } => verify(dir, io),
        PacksCommand::Export { out } => export(out, io),
        PacksCommand::Import { dir } => import(dir, io),
        PacksCommand::Status => status(io),
    };
    let code = match result {
        Ok(code) => code,
        Err(message) => {
            let _ = writeln!(io.stderr, "silverplate: {message}");
            2
        }
    };
    let _ = io.stdout.flush();
    code
}

fn short(copy: &Copy) -> &str {
    &copy.commit[..copy.commit.len().min(SHORT)]
}

fn say(io: &mut Io, line: &str) {
    let _ = writeln!(io.stdout, "{line}");
}

fn warn(io: &mut Io, warning: &str) {
    let _ = writeln!(io.stderr, "silverplate: {warning}");
}

/// The store of the copy, in remote and in copy-only mode.
fn store(io: &Io) -> Result<Store, String> {
    match config::from_env(io.env)? {
        Mode::Remote(c) => {
            let source = remote::identity::SourceIdentity::from_config(&c)?;
            Ok(Store::for_source(c.cache_dir, source))
        }
        Mode::CopyOnly { cache_dir } => Ok(Store::new(cache_dir)),
        Mode::Local => Err(NOT_CONFIGURED.to_string()),
    }
}

fn sync(io: &mut Io) -> Result<i32, String> {
    let config = match config::from_env(io.env)? {
        Mode::Remote(c) => c,
        Mode::CopyOnly { .. } => return Err(SYNC_IN_COPY_ONLY.to_string()),
        Mode::Local => return Err(NOT_CONFIGURED.to_string()),
    };
    let outcome = remote::syncer(&config, Duration::ZERO)?
        .sync_now(remote::now_epoch())
        .map_err(|e| e.0)?;
    let line = match outcome {
        Outcome::Unchanged(c) => format!(
            "up to date: {} (checked {})",
            short(&c),
            format_date(c.checked_at)
        ),
        Outcome::Updated(c, changed) => {
            format!("updated to {} ({changed} files changed)", short(&c))
        }
        // The warning says why GitLab could not be used.
        Outcome::Offline(c, warning) => {
            warn(io, &warning);
            format!(
                "GitLab not reachable; using the copy from {}",
                format_date(c.checked_at)
            )
        }
        Outcome::HeldBack(c, warning) => {
            warn(io, &warning);
            format!("kept the copy from {}", format_date(c.checked_at))
        }
    };
    say(io, &line);
    Ok(0)
}

fn verify(dir: &Path, io: &mut Io) -> Result<i32, String> {
    if !dir.is_dir() {
        return Err(format!("{}: not a folder", dir.display()));
    }
    let problems = verify_config(dir);
    if problems.is_empty() {
        say(io, "ok");
        return Ok(0);
    }
    for problem in &problems {
        warn(io, problem);
    }
    Ok(1)
}

fn export(out: &Path, io: &mut Io) -> Result<i32, String> {
    let store = store(io)?;
    let copy = store
        .read_current()?
        .ok_or_else(|| "no copy of the word lists here to export".to_string())?;
    store.export(&copy, out)?;
    let line = format!(
        "exported {} from {} to {}",
        short(&copy),
        format_date(copy.checked_at),
        out.display()
    );
    say(io, &line);
    Ok(0)
}

fn import(dir: &Path, io: &mut Io) -> Result<i32, String> {
    let store = store(io)?;
    let verify = |staged: &Path| match verify_config(staged).first() {
        None => Ok(()),
        Some(problem) => Err(relative(problem, staged)),
    };
    let line = match store.transaction()?.import(dir, &verify)? {
        ImportOutcome::Imported(c) => {
            format!("imported {} from {}", short(&c), format_date(c.checked_at))
        }
        ImportOutcome::KeptNewer(c) => {
            format!("kept the newer copy from {}", format_date(c.checked_at))
        }
    };
    say(io, &line);
    Ok(0)
}

fn status(io: &mut Io) -> Result<i32, String> {
    let (repo, cache_dir) = match config::from_env(io.env)? {
        Mode::Remote(c) => (shown_url(&c), c.cache_dir),
        Mode::CopyOnly { cache_dir } => (
            "none (copy-only mode; GitLab is not used on this PC)".to_string(),
            cache_dir,
        ),
        Mode::Local => return Err(NOT_CONFIGURED.to_string()),
    };
    say(io, &format!("packs repo: {repo}"));
    // Report stored provenance separately; never label a foreign copy as current.
    let stored = Store::new(cache_dir).read_current()?;
    if let Some(c) = &stored {
        say(io, &format!("stored source: {}", c.source.as_ref().map_or("unknown (legacy copy)", |s| s.as_str())));
    }
    if let Some(c) = &stored {
        if !store(io)?.source_matches(c.source.as_ref()) {
            return Err("stored source differs from the configured packs source".into());
        }
    }
    match stored {
        Some(c) => {
            let lines = format!(
                "commit: {}\nfetched: {}\nchecked: {}",
                c.commit,
                format_date(c.fetched_at),
                format_date(c.checked_at)
            );
            say(io, &lines);
        }
        None => say(io, "no copy"),
    }
    Ok(0)
}

/// The project URL without a user or password, and never the token.
fn shown_url(c: &RemoteConfig) -> String {
    let base = match c.base_url.split_once("://") {
        Some((scheme, host)) => {
            let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
            format!("{scheme}://{host}")
        }
        None => c.base_url.clone(),
    };
    c.token.scrub(&format!("{base}/{}", c.project_path))
}
