mod check;
mod folders;
mod guide;
mod lists;
mod lsp;
mod mcp;
mod output;
mod packs_cmd;
mod paths;
mod personal;
mod personal_cmd;
mod record;
mod remote;
mod report;
#[cfg(feature = "hosted")]
mod serve;
mod summary;
mod upgrade;
mod voice;
mod voice_cmd;

use std::io::IsTerminal;
use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "silverplate", version, about = "Finds jargon in documents")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check documents for jargon.
    Check(check::CheckArgs),
    /// Print the writing guidance for a reader (the golden_apple prompt's text).
    Guide(guide::GuideArgs),
    /// Run the language server.
    Lsp(LspArgs),
    /// Serve the checker to MCP clients over stdin/stdout.
    Mcp(McpArgs),
    /// The local copy of the shared word lists (the packs repo on GitLab).
    Packs(packs_cmd::PacksArgs),
    /// Your own rows: add, list and remove them, or preview one.
    Personal(personal_cmd::PersonalArgs),
    /// What happened to the findings: fired, accepted, overridden and left, per rule.
    Record(summary::RecordArgs),
    /// Write a Markdown and a JSON report of drafts by model and what happened to the findings.
    Report(report::ReportArgs),
    /// Serve the free checker over HTTP (hosted mode).
    #[cfg(feature = "hosted")]
    Serve(serve::ServeArgs),
    /// Scan past writing for words you consistently prefer over common substitutes.
    Voice(voice_cmd::VoiceArgs),
}

#[derive(clap::Args)]
struct McpArgs {
    /// Read the word lists from this folder and never write to it; your own rows and packs
    /// stay in your config folder.
    #[arg(long, value_name = "DIR")]
    lists_dir: Option<PathBuf>,
}

#[derive(clap::Args)]
struct LspArgs {
    /// Read the word lists from this folder and never write to it; your own rows and packs
    /// stay in your config folder.
    #[arg(long, value_name = "DIR")]
    lists_dir: Option<PathBuf>,
}

/// The folders for `--lists-dir`: the lists folder when one is given (it must hold a
/// `config.toml`), otherwise the config folder alone.
fn folders_for(lists_dir: Option<PathBuf>) -> Result<folders::Folders, String> {
    match lists_dir {
        Some(dir) => folders::check_lists_dir(&dir)
            .map(|()| folders::Folders::with_lists(user_config_dir(), dir)),
        None => Ok(folders::Folders::local(user_config_dir())),
    }
}

/// `$XDG_CONFIG_HOME/silverplate`, or `$HOME/.config/silverplate`.
fn user_config_dir() -> PathBuf {
    let home = lists::user_home();
    let xdg = std::env::var("XDG_CONFIG_HOME").ok();
    lists::config_dir_from(xdg.as_deref(), &home)
}

/// `$XDG_STATE_HOME/silverplate`, or `$HOME/.local/state/silverplate`: where the record is kept.
fn user_state_dir() -> PathBuf {
    let home = lists::user_home();
    let xdg = std::env::var("XDG_STATE_HOME").ok();
    record::state_dir_from(xdg.as_deref(), &home)
}

fn main() {
    let cli = Cli::parse();
    let code = match cli.command {
        Command::Check(args) => {
            let mut stdin = std::io::stdin().lock();
            let mut stdout = std::io::stdout().lock();
            let mut stderr = std::io::stderr().lock();
            let mut io = check::Io {
                cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
                config_dir: user_config_dir(),
                state_dir: user_state_dir(),
                stdin: &mut stdin,
                stdout: &mut stdout,
                stderr: &mut stderr,
                tty: std::io::stdout().is_terminal(),
            };
            check::run(&args, &mut io)
        }
        Command::Guide(args) => {
            let mut stdout = std::io::stdout().lock();
            let mut stderr = std::io::stderr().lock();
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            guide::run(&args, &user_config_dir(), &cwd, &mut stdout, &mut stderr)
        }
        Command::Lsp(args) => match folders_for(args.lists_dir)
            .map_err(Into::into)
            .and_then(lsp::run)
        {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("silverplate: lsp: {e}");
                1
            }
        },
        Command::Mcp(args) => {
            match folders_for(args.lists_dir)
                .map_err(Into::into)
                .and_then(|folders| mcp::run(folders, user_state_dir()))
            {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("silverplate: mcp: {e}");
                    1
                }
            }
        }
        Command::Packs(args) => {
            let mut stdout = std::io::stdout().lock();
            let mut stderr = std::io::stderr().lock();
            let mut io = packs_cmd::Io {
                env: &|key| std::env::var(key).ok(),
                stdout: &mut stdout,
                stderr: &mut stderr,
            };
            packs_cmd::run(&args, &mut io)
        }
        Command::Personal(args) => {
            let mut stdout = std::io::stdout().lock();
            let mut stderr = std::io::stderr().lock();
            let mut io = personal_cmd::Io {
                cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
                config_dir: user_config_dir(),
                state_dir: user_state_dir(),
                stdout: &mut stdout,
                stderr: &mut stderr,
            };
            personal_cmd::run(&args, &mut io)
        }
        Command::Record(args) => {
            let mut stdout = std::io::stdout().lock();
            let mut stderr = std::io::stderr().lock();
            summary::run(
                &args,
                &user_config_dir(),
                &user_state_dir(),
                &mut stdout,
                &mut stderr,
            )
        }
        Command::Report(args) => {
            let mut stdout = std::io::stdout().lock();
            let mut stderr = std::io::stderr().lock();
            report::run(
                &args,
                &user_config_dir(),
                &user_state_dir(),
                &mut stdout,
                &mut stderr,
            )
        }
        #[cfg(feature = "hosted")]
        Command::Serve(args) => match serve::run(args) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("silverplate serve: {e}");
                1
            }
        },
        Command::Voice(args) => {
            let mut stdout = std::io::stdout().lock();
            let mut stderr = std::io::stderr().lock();
            let mut io = voice_cmd::Io {
                config_dir: user_config_dir(),
                stdout: &mut stdout,
                stderr: &mut stderr,
            };
            voice_cmd::run(&args, &mut io)
        }
    };
    std::process::exit(code);
}
