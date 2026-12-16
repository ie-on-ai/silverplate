//! `silverplate check`: read every file, check it, then print everything at once.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use clap::{Args, ValueEnum};
use silverplate_core::{check, cli_view, Finding, Format, Language};

use crate::lists::{self, ListOptions};
use crate::output;
use crate::paths::{display_path, suffix};
use crate::record::{self, CheckInput, Via};

#[derive(Clone, Copy, ValueEnum)]
enum FormatArg {
    Org,
    Md,
    Html,
    Txt,
    Json,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum LanguageArg {
    Ko,
    En,
}

impl LanguageArg {
    pub(crate) fn language(self) -> Language {
        match self {
            LanguageArg::Ko => Language::Korean,
            LanguageArg::En => Language::English,
        }
    }
}

#[derive(Args)]
#[command(infer_long_args = true)]
pub struct CheckArgs {
    /// Files to check; `-` reads standard input.
    #[arg(required = true, value_name = "FILE")]
    files: Vec<String>,

    /// Another terms CSV (repeatable).
    #[arg(long, value_name = "CSV")]
    terms: Vec<PathBuf>,

    /// Do not load the default packs from the config file.
    #[arg(long)]
    no_default_terms: bool,

    /// Check for one reader: add its word layer (`readers/<ID>/` in the config folder); an
    /// engineer reader drops the management rows of every list.
    #[arg(long, value_name = "ID")]
    reader: Option<String>,

    /// Add the rows of a pack chosen by name (`named_packs` in config.toml); repeat it, or
    /// give several ids separated by commas.
    #[arg(long = "pack", value_name = "ID")]
    packs: Vec<String>,

    /// Treat every input as written in this language instead of detecting it.
    #[arg(long, value_enum)]
    language: Option<LanguageArg>,

    /// The model that wrote the text, recorded with the check, e.g. claude-opus-5-5.
    /// Default: SILVERPLATE_MODEL.
    #[arg(long, value_name = "NAME")]
    model: Option<String>,

    /// Print findings as JSON.
    #[arg(long)]
    json: bool,

    /// Treat every input as this format instead of going by its suffix.
    #[arg(long, value_enum)]
    format: Option<FormatArg>,

    /// Record the check under this name instead of the file's path (one input, a file or `-`).
    #[arg(long, value_name = "NAME")]
    document: Option<String>,

    /// Record the check even with `--no-default-terms` or `--terms`.
    #[arg(long, conflicts_with = "no_record")]
    record: bool,

    /// Do not record the check.
    #[arg(long)]
    no_record: bool,

    /// Read the word lists from this folder (one with a `config.toml`, such as the Claude
    /// Desktop extension's `lists` folder); your own rows and packs stay in your config folder.
    #[arg(long, value_name = "DIR")]
    lists_dir: Option<PathBuf>,
}

/// Everything `run` touches outside itself, so tests can stand in for it.
pub struct Io<'a> {
    pub cwd: PathBuf,
    pub config_dir: PathBuf,
    /// Where the record is kept.
    pub state_dir: PathBuf,
    pub stdin: &'a mut dyn Read,
    pub stdout: &'a mut dyn Write,
    pub stderr: &'a mut dyn Write,
    pub tty: bool,
}

impl FormatArg {
    fn format(self) -> Format {
        match self {
            FormatArg::Org => Format::Org,
            FormatArg::Md => Format::Markdown,
            FormatArg::Txt => Format::Text,
            FormatArg::Html => Format::Html,
            FormatArg::Json => Format::Json,
        }
    }
}

/// Decodes one input as Python's `read_text` does: strict UTF-8, universal newlines.
pub fn decode(name: &str, bytes: Vec<u8>) -> Result<String, String> {
    let text = String::from_utf8(bytes).map_err(|e| format!("{name}: {e}"))?;
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Reads one input: a file, or standard input for `-`.
fn read_input(arg: &str, io: &mut Io) -> Result<(String, String), String> {
    let mut bytes = Vec::new();
    let name = if arg == "-" {
        io.stdin
            .read_to_end(&mut bytes)
            .map_err(|e| format!("<stdin>: {e}"))?;
        "<stdin>".to_string()
    } else {
        let name = display_path(arg);
        bytes = std::fs::read(arg).map_err(|e| format!("{name}: {e}"))?;
        name
    };
    let text = decode(&name, bytes)?;
    Ok((name, text))
}

pub fn run(args: &CheckArgs, io: &mut Io) -> i32 {
    if args.document.is_some() && args.files.len() != 1 {
        let _ = writeln!(io.stderr, "silverplate: --document needs exactly one input");
        return 2;
    }
    let folders = match &args.lists_dir {
        Some(dir) => match crate::folders::check_lists_dir(dir) {
            Ok(()) => crate::folders::Folders::with_lists(io.config_dir.clone(), dir.clone()),
            Err(e) => {
                let _ = writeln!(io.stderr, "silverplate: {e}");
                return 2;
            }
        },
        None => crate::folders::Folders::local(io.config_dir.clone()),
    };
    // A check against other lists than the writer's is a measurement, not writing.
    let measurement = args.no_default_terms || !args.terms.is_empty();
    let recording = !args.no_record && (args.record || !measurement) && record::enabled();
    let mut record_failed = false;
    let packs = crate::mcp::parse_pack_ids(Some(&args.packs.join(",")));
    // Lists load lazily, once per language, in the order first needed.
    let mut loads: Vec<(Language, lists::Loaded)> = Vec::new();
    // The warnings printed so far: each is printed once a run.
    let mut printed: HashSet<String> = HashSet::new();

    let mut results: Vec<(String, Finding)> = Vec::new();
    for arg in &args.files {
        let (name, text) = match read_input(arg, io) {
            Ok(read) => read,
            Err(message) => {
                let _ = writeln!(io.stderr, "silverplate: {message}");
                return 2;
            }
        };
        let format = match (args.format, arg.as_str()) {
            (Some(chosen), _) => chosen.format(),
            (None, "-") => Format::Markdown,
            (None, _) => Format::from_suffix(&suffix(arg)),
        };
        let language = match lists::resolve_language(
            args.language.map(LanguageArg::language),
            Some(&io.cwd),
            &text,
            format,
        ) {
            Ok(language) => language,
            Err(e) => {
                let _ = writeln!(io.stderr, "silverplate: {}", e.named(&name));
                return 2;
            }
        };
        let index = match loads.iter().position(|(l, _)| *l == language) {
            Some(index) => index,
            None => {
                let options = ListOptions {
                    config_dir: io.config_dir.clone(),
                    project_dir: Some(io.cwd.clone()),
                    default_packs: !args.no_default_terms,
                    extra_terms: args.terms.clone(),
                    reader: args.reader.clone(),
                    packs: packs.clone(),
                    language: Some(language),
                    personal_dir: Some(folders.personal_dir()),
                };
                let loaded = match folders.load(options) {
                    Ok(loaded) => loaded,
                    Err(e) => {
                        let _ = writeln!(io.stderr, "silverplate: {e}");
                        return 2;
                    }
                };
                // Each language loads the lists again, with the same warnings about them;
                // one about the document names the input that met it first.
                for warning in &loaded.warnings {
                    if !printed.insert(warning.clone()) {
                        continue;
                    }
                    let _ = if loaded.document_warnings.contains(warning) {
                        writeln!(io.stderr, "silverplate: {name}: {warning}")
                    } else {
                        writeln!(io.stderr, "silverplate: {warning}")
                    };
                }
                loads.push((language, loaded));
                loads.len() - 1
            }
        };
        let found = match check(&text, format, &loads[index].1.terms) {
            Ok(found) => found,
            Err(e) => {
                let _ = writeln!(io.stderr, "silverplate: {name}: {e}");
                return 2;
            }
        };
        if recording {
            let doc = match (&args.document, arg.as_str()) {
                (Some(document), _) => Some(record::doc_key_for_name(document)),
                (None, "-") => None,
                (None, path) => Some(record::doc_key_for_path(Path::new(path))),
            };
            let input = CheckInput {
                via: Via::Cli,
                doc,
                text: &text,
                format,
                loaded: &loads[index].1,
                findings: &found,
                model: record::model_from(args.model.as_deref()),
            };
            // The record never changes the check's result; a failure is said once a run.
            if let Err(e) = record::record_check(&io.state_dir, &input) {
                if !record_failed {
                    record_failed = true;
                    let _ = writeln!(
                        io.stderr,
                        "silverplate: record: {e}; the check result is unchanged"
                    );
                }
            }
        }
        results.extend(cli_view(&found).map(|f| (name.clone(), f.clone())));
    }

    // A write error (a closed pipe) ends the output quietly; the exit code stays.
    let first = loads.first().map(|(_, loaded)| loaded);
    let _ = print_results(args, first, &results, io);
    i32::from(!results.is_empty())
}

fn print_results(
    args: &CheckArgs,
    loaded: Option<&lists::Loaded>,
    results: &[(String, Finding)],
    io: &mut Io,
) -> std::io::Result<()> {
    if args.json {
        io.stdout.write_all(output::json(results).as_bytes())?;
    } else {
        if let (true, Some(greeting)) = (io.tty, loaded.and_then(|l| l.greeting.as_ref())) {
            writeln!(io.stdout, "{greeting}")?;
        }
        io.stdout.write_all(output::text(results).as_bytes())?;
        if let (true, Some(farewell)) = (io.tty, loaded.and_then(|l| l.farewell.as_ref())) {
            writeln!(io.stdout, "{farewell}")?;
        }
    }
    io.stdout.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::io::BufWriter;

    #[derive(Parser)]
    struct Cmd {
        #[command(flatten)]
        args: CheckArgs,
    }

    #[test]
    fn json_output_is_flushed_before_run_returns() {
        let dir = tempfile::TempDir::new().unwrap();
        let csv = dir.path().join("t.csv");
        std::fs::write(&csv, "term,regex,gloss,action\n플릿,,전장비,replace\n").unwrap();
        let csv = csv.to_str().unwrap();
        let Cmd { args } =
            Cmd::parse_from(["check", "--no-default-terms", "--terms", csv, "--json", "-"]);
        let mut stdin = "플릿 확인\n".as_bytes();
        let mut stdout = BufWriter::new(Vec::new());
        let mut stderr = Vec::new();
        let code = run(
            &args,
            &mut Io {
                cwd: dir.path().to_path_buf(),
                config_dir: dir.path().join("xdg"),
                state_dir: dir.path().join("state"),
                stdin: &mut stdin,
                stdout: &mut stdout,
                stderr: &mut stderr,
                tty: false,
            },
        );
        assert_eq!(code, 1);
        assert_eq!(
            String::from_utf8_lossy(stdout.buffer()),
            "",
            "output left in the buffer"
        );
        let printed = String::from_utf8(stdout.get_ref().clone()).unwrap();
        assert!(printed.contains("\"term\": \"플릿\""), "{printed}");
    }
}
