//! `silverplate guide`: the writing guidance for a reader, the text the `writing_guide`
//! MCP tool gives, for a shell or a client without the MCP server.

use std::io::Write;
use std::path::Path;

#[derive(clap::Args)]
pub struct GuideArgs {
    /// Write for one reader: its words and guide (`readers/<ID>/` in the config folder).
    #[arg(long, value_name = "ID")]
    reader: Option<String>,
    /// Add the guidance of a pack chosen by name (`named_packs` in config.toml); repeat it,
    /// or give several ids separated by commas.
    #[arg(long = "pack", value_name = "ID")]
    packs: Vec<String>,
    /// The language of the guidance: `ko` or `en`. Without it, the current folder's
    /// `.silverplate.toml` `language`, then Korean.
    #[arg(long, value_enum, value_name = "LANG")]
    language: Option<crate::check::LanguageArg>,
}

/// Prints the guidance to `stdout` and returns 0, warnings or not (they are in the text).
/// Reads the current folder's `.silverplate.toml` in full, and its `.jargon-terms.csv`, as
/// `check` does. Returns 2 when the lists (that file included) do not load or the reader or a
/// pack is unknown, with the message on `stderr`.
pub fn run(
    args: &GuideArgs,
    config_dir: &Path,
    cwd: &Path,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    let joined = args.packs.join(",");
    let packs = crate::mcp::parse_pack_ids(Some(&joined));
    match crate::mcp::guide(
        &crate::folders::Folders::local(config_dir.to_path_buf()),
        Some(cwd.to_path_buf()),
        args.reader.as_deref(),
        &packs,
        args.language.map(crate::check::LanguageArg::language),
        crate::mcp::Mode::Local,
    ) {
        Ok(guide) => {
            // The text ends in a newline already. A write error (a closed pipe) ends the
            // output quietly, as in `check`.
            let _ = stdout.write_all(guide.text.as_bytes());
            0
        }
        Err(message) => {
            let _ = writeln!(stderr, "silverplate: {message}");
            2
        }
    }
}
