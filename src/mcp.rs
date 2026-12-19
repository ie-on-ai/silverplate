//! `silverplate mcp`: the checker as an MCP server, newline-delimited JSON-RPC 2.0 on
//! stdin/stdout. Nothing but MCP messages may reach stdout.

mod prompt;
mod tools;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use silverplate_core::{Audience, Language};

use crate::folders::Folders;
use crate::upgrade::{self, Program};

pub(crate) use tools::parse_pack_ids;

/// Which server this is: the one on the writer's computer, or the public hosted one.
/// Hosted offers `check_text`, `writing_guide` and the prompt only, reads no folder, reader,
/// packs repo or personal row, and keeps no record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Local,
    Hosted,
}

/// The assembled writing guidance: the `golden_apple` prompt's text, which the
/// `writing_guide` tool and `silverplate guide` give as well.
pub(crate) struct Guide {
    pub text: String,
    pub warnings: Vec<String>,
    pub audience: Audience,
}

/// The guidance for `reader` (management with none) with the packs chosen by name in
/// `packs`, and the folder's `.silverplate.toml` in full when `project_dir` is given. `language` is the
/// guide's language: the given one, else the folder's, else Korean. The lists are reloaded on every call. An unknown reader or pack is an error
/// whose message starts with `unknown reader` or `unknown pack`.
pub(crate) fn guide(
    folders: &Folders,
    project_dir: Option<PathBuf>,
    reader: Option<&str>,
    packs: &[String],
    language: Option<Language>,
    mode: Mode,
) -> Result<Guide, String> {
    let language = crate::lists::guide_language(language, project_dir.as_deref())
        .map_err(|e| e.to_string())?;
    let loaded = tools::load_lists(folders, project_dir, reader, packs, Some(language), mode)?;
    // The hosted server has no readers to offer.
    let readers = match mode {
        Mode::Local => crate::lists::readers(&loaded.config_dir).map_err(|e| e.to_string())?,
        Mode::Hosted => Vec::new(),
    };
    let named = crate::lists::named_packs(&loaded.config_dir).map_err(|e| e.to_string())?;
    Ok(Guide {
        text: prompt::golden_apple(&loaded, &readers, &named, mode),
        warnings: prompt::warnings(&loaded),
        audience: loaded.audience,
    })
}

/// The first error or warning a caller of the hosted server could meet that is the config's
/// fault, not the caller's: the lists of `config_dir` are loaded as the hosted `check_text` and
/// `writing_guide` load them, for Korean and for English, with the default packs alone and with
/// each pack chosen by name that serves that language. `None` when every one loads cleanly.
#[cfg(feature = "hosted")]
pub(crate) fn hosted_config_problem(config_dir: &Path) -> Option<String> {
    let named = match crate::lists::named_packs(config_dir) {
        Ok(named) => named,
        Err(e) => return Some(e.to_string()),
    };
    for language in [Language::Korean, Language::English] {
        let chosen = named
            .iter()
            .filter(|pack| pack.loads_for(Some(language)))
            .map(|pack| vec![pack.id.clone()]);
        for packs in std::iter::once(Vec::new()).chain(chosen) {
            match guide(
                &Folders::local(config_dir.to_path_buf()),
                None,
                None,
                &packs,
                Some(language),
                Mode::Hosted,
            ) {
                Ok(guide) => {
                    if let Some(warning) = guide.warnings.into_iter().next() {
                        return Some(warning);
                    }
                }
                Err(e) => return Some(e),
            }
        }
    }
    None
}

/// Initialization-based protocol versions this server speaks, newest first.
pub(crate) const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18"];

/// Sent at `initialize`, so a client with no jargon-checking skill of its own
/// knows how to act on the findings.
pub(crate) const INSTRUCTIONS: &str = "silverplate checks Korean and English drafts for words \
their reader would stumble on, using the configured word lists: management (executives, \
division heads, production managers) by default, or the engineer or other reader named with \
`reader`, and for Markdown **bold** left in org and HTML. Fix each finding: \
replace — use the gloss instead, then reread the sentence; unexplained — at the first use in \
running text write \"plain words(TERM)\", and ask the user if you cannot explain it correctly; \
markdown-leak — org *bold*, HTML <strong>; markup — fix the markup as the gloss says; as written it does not render (skip-marker: a `silverplate: off` with no `on`, so the rest of the document was not checked). A clean result covers only listed words; it is not a \
full readability review. Reports for a specific reader: pass `reader` (see `list_readers`) to \
the checks. Before drafting a report or dispatch, start from the golden_apple prompt: it is for \
management unless the user names an engineer reader. A client that cannot show prompts gets the \
same text from the writing_guide tool. To propose a word, ask the user first, then use \
suggest_term: with a packs repo configured it sends a suggestion and changes nothing until it is \
accepted; with none on this computer it adds a personal row that is live at once. When the user \
disagrees with a finding, preview a personal row with add_personal_row and add it only after \
their yes. The writer may have packs of their own, for an audience such as a blog or a talk: \
list_packs shows them; name one in packs when the draft is for that audience. When the writer \
says a word is fine, hard, or better said another way for one audience, preview a row for their \
pack with add_personal_row (pack, and pack_name for a new pack) and add it only after their yes. \
When you call check_text or check_file, pass your own model name as `model`. When the writer asks \
to learn their voice from past writing, call scan_voice on the files or folders they name, show \
the proposals (and any hits on a current draft), and call add_personal_row (with regex and an \
explicit pack or all) only for rows the writer approves.";

/// Sent at `initialize` by the hosted server.
pub(crate) const HOSTED_INSTRUCTIONS: &str = "silverplate checks Korean and English drafts for \
words and habits their reader would stumble on: jargon, wordy phrases, habits of AI writing, and \
markup that will not render. Its word lists are written for a report to a manager; for writing \
that will be published, such as a blog post, add the `public` pack (Korean). Before drafting, get \
the writing_guide with `language` set to ko or en. After drafting, check the text with check_text \
and fix each finding: replace — use the gloss instead, then reread the sentence; unexplained — at \
the first use in running text write \"plain words(TERM)\", and ask the user if you cannot explain \
it correctly; markdown-leak — org *bold*, HTML <strong>; markup — fix the markup as the gloss \
says; as written it does not render (skip-marker: a `silverplate: off` with no `on`, so the rest \
of the document was not checked). A clean result covers only listed words; it is not a full \
proofreading. This server keeps no text: each draft is checked and dropped.";

/// A JSON-RPC error: protocol-level failures, not tool results.
pub(crate) struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    pub(crate) fn new(code: i64, message: impl Into<String>) -> RpcError {
        RpcError {
            code,
            message: message.into(),
        }
    }
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Serves until stdin closes. Checks and personal-row changes are recorded in `state_dir`. Reads raw lines, so a line that is not UTF-8 gets a
/// parse error instead of ending the session.
///
/// Before each line it looks for a replaced program file. When a sound one is there it
/// `exec`s it, handing over the bytes not yet handled, so the client sees one server that
/// carries on. A process started that way less than a minute ago does not swap again, and
/// one whose `exec` failed does not try again.
pub fn run(folders: Folders, state_dir: PathBuf) -> Result<(), BoxError> {
    let program = Program::current();
    let mut stdin = raw_stdin();
    let mut stdout = std::io::stdout().lock();
    let mut buf: Vec<u8> = Vec::new();
    let mut initialized = false;
    let mut born: Option<upgrade::Handover> = None;
    let mut failed_at: Option<u64> = None;
    if let Some(handover) = upgrade::take_handover() {
        // A hand-over that cannot be read is ignored: start fresh.
        if let Some(unread) = upgrade::unhex(&handover.unread) {
            buf = unread;
            initialized = handover.initialized;
            if initialized {
                for method in ["notifications/tools/list_changed", "notifications/prompts/list_changed"] {
                    let note = json!({"jsonrpc": "2.0", "method": method});
                    writeln!(stdout, "{note}")?;
                }
                stdout.flush()?;
            }
            born = Some(upgrade::Handover { unread: String::new(), ..handover });
        }
    }
    let mut chunk = [0u8; 8192];
    let mut eof = false;
    loop {
        while let Some(end) = buf.iter().position(|&b| b == b'\n') {
            let blank = std::str::from_utf8(&buf[..end]).is_ok_and(|t| t.trim().is_empty());
            if blank {
                buf.drain(..=end);
                continue;
            }
            // The new program is started with the same `--lists-dir` and refuses a folder
            // without its config, so no swap while an install is still writing it.
            let lists_whole =
                folders.lists.as_deref().is_none_or(|dir| crate::folders::check_lists_dir(dir).is_ok());
            if lists_whole && swap_allowed(born.as_ref(), failed_at, unix_now(), buf.len()) {
                if let Some(path) = program.replacement() {
                    let handover = upgrade::Handover {
                        v: 1,
                        at: unix_now(),
                        initialized,
                        unread: upgrade::hex(&buf),
                    };
                    stdout.flush()?;
                    let error = exec_program(&path, &serde_json::to_string(&handover)?);
                    eprintln!("silverplate: could not switch to the new program: {error}");
                    failed_at = Some(unix_now());
                }
            }
            let line: Vec<u8> = buf.drain(..=end).take(end).collect();
            serve_line(&line, &folders, &state_dir, &mut initialized, &mut stdout)?;
        }
        if eof {
            if !buf.is_empty() {
                serve_line(&buf, &folders, &state_dir, &mut initialized, &mut stdout)?;
            }
            return Ok(());
        }
        match stdin.read(&mut chunk) {
            Ok(0) => eof = true,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// The hand-over travels hex-encoded in one environment variable; beyond this many bytes
/// `exec` can fail (E2BIG), so a line that large is served by the program that has it.
const MAX_HANDOVER_HEX: usize = 60_000;
/// After a failed `exec`, and after being started by one, no swap for this long.
const SWAP_PAUSE_SECS: u64 = 60;

/// Whether to look for a replacement before the next line: not within a minute of being
/// started by a hand-over or of a failed `exec`, and not with more than
/// `MAX_HANDOVER_HEX / 2` unread bytes (the swap happens at a later, smaller line).
fn swap_allowed(
    born: Option<&upgrade::Handover>,
    failed_at: Option<u64>,
    now: u64,
    unread_len: usize,
) -> bool {
    !upgrade::recently_swapped(born, now)
        && failed_at.is_none_or(|t| now.saturating_sub(t) >= SWAP_PAUSE_SECS)
        && unread_len <= MAX_HANDOVER_HEX / 2
}

fn serve_line(
    line: &[u8],
    folders: &Folders,
    state_dir: &Path,
    initialized: &mut bool,
    stdout: &mut impl Write,
) -> Result<(), BoxError> {
    let reply = match std::str::from_utf8(line) {
        Ok(text) if text.trim().is_empty() => return Ok(()),
        Ok(text) => {
            if text.contains("notifications/initialized")
                && parse(text).is_ok_and(|m| m["method"] == "notifications/initialized")
            {
                *initialized = true;
            }
            handle(text, folders, state_dir, Mode::Local)
        }
        Err(e) => Some(error_reply(
            Value::Null,
            -32700,
            &format!("parse error: {e}"),
        )),
    };
    if let Some(reply) = reply {
        let mut text = serde_json::to_string(&reply)?;
        text.push('\n');
        stdout.write_all(text.as_bytes())?;
        stdout.flush()?;
    }
    Ok(())
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Stdin without the standard library's buffer, so every byte read is a byte in our own
/// buffer and none is stranded when the process is replaced.
#[cfg(unix)]
fn raw_stdin() -> impl Read {
    use std::os::fd::FromRawFd;
    struct Fd0(std::mem::ManuallyDrop<std::fs::File>);
    impl Read for Fd0 {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.0.read(buf) {
                // A closed stdin is the end of input, as for std's Stdin.
                Err(e) if e.raw_os_error() == Some(9) => Ok(0),
                other => other,
            }
        }
    }
    // SAFETY: fd 0 stays open for the life of the process; ManuallyDrop never closes it.
    Fd0(std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(0) }))
}

#[cfg(not(unix))]
fn raw_stdin() -> impl Read {
    std::io::stdin()
}

/// Replaces this process with `path`; only returns the error when that failed.
#[cfg(unix)]
fn exec_program(path: &Path, handover: &str) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    std::process::Command::new(path)
        .args(std::env::args_os().skip(1))
        .env("SILVERPLATE_HANDOVER", handover)
        .exec()
}

#[cfg(not(unix))]
fn exec_program(_path: &Path, _handover: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, "not supported here")
}

/// One message in, at most one message out (`None` for notifications and responses).
pub(crate) fn handle(
    line: &str,
    folders: &Folders,
    state_dir: &Path,
    mode: Mode,
) -> Option<Value> {
    match parse(line) {
        Ok(message) => handle_message(&message, folders, state_dir, mode),
        Err(error) => Some(error),
    }
}

/// The message in `line`, or the parse error to answer with.
pub(crate) fn parse(line: &str) -> Result<Value, Value> {
    serde_json::from_str(line)
        .map_err(|e| error_reply(Value::Null, -32700, &format!("parse error: {e}")))
}

/// As `handle`, for a message already parsed.
pub(crate) fn handle_message(
    message: &Value,
    folders: &Folders,
    state_dir: &Path,
    mode: Mode,
) -> Option<Value> {
    let Some(object) = message.as_object() else {
        return Some(error_reply(
            Value::Null,
            -32600,
            "invalid request: expected one JSON object",
        ));
    };
    let id = object.get("id").cloned();
    let method = object.get("method").and_then(Value::as_str);
    match (id, method) {
        (Some(id), Some(method)) => {
            Some(match dispatch(method, object.get("params"), folders, state_dir, mode) {
                Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                Err(e) => error_reply(id, e.code, &e.message),
            })
        }
        (Some(id), None) if !object.contains_key("result") && !object.contains_key("error") => {
            Some(error_reply(id, -32600, "invalid request: no method"))
        }
        // Notifications, and responses to requests this server never sends.
        _ => None,
    }
}

fn dispatch(
    method: &str,
    params: Option<&Value>,
    folders: &Folders,
    state_dir: &Path,
    mode: Mode,
) -> Result<Value, RpcError> {
    match method {
        "initialize" => Ok(initialize(params, mode, folders)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools::definitions(mode, folders)})),
        "tools/call" => {
            let params = params.unwrap_or(&Value::Null);
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Err(RpcError::new(-32602, "tools/call needs a tool name"));
            };
            let empty = json!({});
            let arguments = params.get("arguments").unwrap_or(&empty);
            tools::call(name, arguments, folders, state_dir, mode)
        }
        "prompts/list" => Ok(json!({"prompts": [prompt_definition(mode)]})),
        "prompts/get" => prompt_get(params.unwrap_or(&Value::Null), folders, mode),
        _ => Err(RpcError::new(-32601, format!("method not found: {method}"))),
    }
}

fn prompt_definition(mode: Mode) -> Value {
    if mode == Mode::Hosted {
        return json!({
            "name": "golden_apple",
            "title": "Write a report (golden apple)",
            "description": tools::HOSTED_GOLDEN_APPLE_DESCRIPTION,
            "arguments": [
                {
                    "name": "packs",
                    "description": tools::PACKS_DESCRIPTION,
                    "required": false,
                },
                {
                    "name": "language",
                    "description": tools::HOSTED_GUIDE_LANGUAGE_DESCRIPTION,
                    "required": false,
                },
            ],
        });
    }
    json!({
        "name": "golden_apple",
        "title": "Write a report or dispatch (golden apple)",
        "description": "Writing guidance and the word list, so the draft uses fitting words from \
    the start: for management, unless a reader for engineers is named.",
        "arguments": [
            {
                "name": "reader",
                "description": "Id of a reader whose word layer is added; an engineer reader gets \
    the engineer guide and words instead of the management ones (see the list_readers tool).",
                "required": false,
            },
            {
                "name": "packs",
                "description": tools::LOCAL_PACKS_DESCRIPTION,
                "required": false,
            },
            {
                "name": "language",
                "description": tools::LANGUAGE_DESCRIPTION,
                "required": false,
            },
            {
                "name": "project_dir",
                "description": tools::GUIDE_PROJECT_DIR_DESCRIPTION,
                "required": false,
            },
        ],
    })
}

/// `prompts/get`. The lists are reloaded on every call. This method has no `isError`,
/// so every failure is a protocol error.
fn prompt_get(params: &Value, folders: &Folders, mode: Mode) -> Result<Value, RpcError> {
    let name = params.get("name").and_then(Value::as_str);
    if name != Some("golden_apple") {
        return Err(RpcError::new(
            -32602,
            format!("unknown prompt: {}", name.unwrap_or("(no name)")),
        ));
    }
    let empty = serde_json::Map::new();
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(map)) => map,
        Some(_) => return Err(RpcError::new(-32602, "arguments must be an object")),
    };
    let allowed: &[&str] = match mode {
        Mode::Local => &["reader", "packs", "language", "project_dir"],
        Mode::Hosted => &["packs", "language"],
    };
    let args = tools::string_args("golden_apple", arguments, allowed, None)
    .map_err(|m| RpcError::new(-32602, m))?;
    let packs = tools::parse_pack_ids(args.get("packs").copied());
    let language = tools::parse_language(args.get("language").copied())
        .map_err(|m| RpcError::new(-32602, m))?;
    let project_dir = tools::project_dir_arg(args.get("project_dir").copied())
        .map_err(|m| RpcError::new(-32602, m))?;
    let guide = guide(
        folders,
        project_dir,
        args.get("reader").copied(),
        &packs,
        language,
        mode,
    )
    .map_err(|m| {
        let code = if m.starts_with("unknown reader") || m.starts_with("unknown pack") {
            -32602
        } else {
            -32603
        };
        RpcError::new(code, m)
    })?;
    Ok(json!({
        "description": if guide.audience == Audience::Engineer {
            "Write for an engineer reader with the golden apple words"
        } else {
            "Write for management with the golden apple words"
        },
        "messages": [{
            "role": "user",
            "content": {"type": "text", "text": guide.text},
        }],
    }))
}

/// The sentence of [`INSTRUCTIONS`] on `suggest_term`, left out where the tool is not offered.
const SUGGEST_INSTRUCTION: &str = " To propose a word, ask the user first, then use \
suggest_term: with a packs repo configured it sends a suggestion and changes nothing until it is \
accepted; with none on this computer it adds a personal row that is live at once.";

/// What the local server sends at `initialize`.
fn local_instructions(folders: &Folders) -> String {
    if tools::offers_suggestions(folders) {
        INSTRUCTIONS.to_string()
    } else {
        INSTRUCTIONS.replace(SUGGEST_INSTRUCTION, "")
    }
}

fn initialize(params: Option<&Value>, mode: Mode, folders: &Folders) -> Value {
    let requested = params
        .and_then(|p| p.get("protocolVersion"))
        .and_then(Value::as_str);
    let version = match requested {
        Some(v) if PROTOCOL_VERSIONS.contains(&v) => v,
        _ => PROTOCOL_VERSIONS[0],
    };
    json!({
        "protocolVersion": version,
        "capabilities": match mode {
            Mode::Local => json!({"tools": {"listChanged": true}, "prompts": {"listChanged": true}}),
            // The hosted server never swaps its program, so it promises no list change.
            Mode::Hosted => json!({"tools": {}, "prompts": {}}),
        },
        "serverInfo": {"name": "silverplate", "version": env!("CARGO_PKG_VERSION")},
        "instructions": match mode {
            Mode::Local => local_instructions(folders),
            Mode::Hosted => HOSTED_INSTRUCTIONS.to_string(),
        },
    })
}

fn error_reply(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn born_at(at: u64) -> upgrade::Handover {
        upgrade::Handover { v: 1, at, initialized: true, unread: String::new() }
    }

    #[test]
    fn a_swap_waits_a_minute_after_birth_and_after_a_failed_exec() {
        assert!(swap_allowed(None, None, 1000, 10));
        assert!(!swap_allowed(Some(&born_at(960)), None, 1000, 10));
        assert!(swap_allowed(Some(&born_at(939)), None, 1000, 10));
        assert!(!swap_allowed(None, Some(950), 1000, 10));
        assert!(!swap_allowed(None, Some(941), 1000, 10));
        assert!(swap_allowed(None, Some(940), 1000, 10));
    }

    #[test]
    fn a_pending_line_too_large_for_the_environment_does_not_swap() {
        assert!(swap_allowed(None, None, 1000, MAX_HANDOVER_HEX / 2));
        assert!(!swap_allowed(None, None, 1000, MAX_HANDOVER_HEX / 2 + 1));
    }

    fn rpc(method: &str, params: Value) -> String {
        json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string()
    }

    fn example_config() -> tempfile::TempDir {
        fn copy(from: &Path, to: &Path) {
            std::fs::create_dir_all(to).unwrap();
            for entry in std::fs::read_dir(from).unwrap() {
                let entry = entry.unwrap();
                let target = to.join(entry.file_name());
                if entry.file_type().unwrap().is_dir() {
                    copy(&entry.path(), &target);
                } else {
                    std::fs::copy(entry.path(), target).unwrap();
                }
            }
        }
        let dir = tempfile::tempdir().unwrap();
        copy(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/config"),
            dir.path(),
        );
        dir
    }

    fn call(mode: Mode, config: &Path, state: &Path, method: &str, params: Value) -> Value {
        let folders = Folders::local(config.to_path_buf());
        handle(&rpc(method, params), &folders, state, mode).expect("a reply")
    }

    fn call_tool(mode: Mode, config: &Path, state: &Path, name: &str, arguments: Value) -> Value {
        call(
            mode,
            config,
            state,
            "tools/call",
            json!({"name": name, "arguments": arguments}),
        )
    }

    fn keys(schema: &Value) -> BTreeSet<String> {
        schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect()
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn hosted_lists_only_the_free_tier_tools() {
        let config = example_config();
        let state = tempfile::tempdir().unwrap();
        let reply = call(Mode::Hosted, config.path(), state.path(), "tools/list", json!({}));
        let tools = reply["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["check_text", "writing_guide"]);
        assert_eq!(
            keys(&tools[0]["inputSchema"]),
            set(&["text", "format", "packs", "language"])
        );
        assert_eq!(keys(&tools[1]["inputSchema"]), set(&["packs", "language"]));
    }

    #[test]
    fn hosted_refuses_local_only_tools() {
        let config = example_config();
        let state = tempfile::tempdir().unwrap();
        for (tool, args) in [
            ("add_personal_row", json!({"term": "x", "kind": "keep"})),
            ("scan_voice", json!({"paths": ["/tmp"]})),
        ] {
            let reply = call_tool(Mode::Hosted, config.path(), state.path(), tool, args);
            assert_eq!(reply["error"]["code"], -32602, "{tool}: {reply}");
            assert!(
                reply["error"]["message"]
                    .as_str()
                    .unwrap()
                    .starts_with("unknown tool"),
                "{tool}: {reply}"
            );
        }
    }

    #[test]
    fn hosted_check_text_refuses_reader_and_project_dir() {
        let config = example_config();
        let state = tempfile::tempdir().unwrap();
        for argument in ["reader", "project_dir", "document"] {
            let reply = call_tool(
                Mode::Hosted,
                config.path(),
                state.path(),
                "check_text",
                json!({"text": "x", argument: "executive"}),
            );
            assert_eq!(reply["result"]["isError"], true, "{argument}");
            let text = reply["result"]["content"][0]["text"].as_str().unwrap();
            assert!(
                text.contains(&format!("unknown argument: {argument}")),
                "{text}"
            );
        }
    }

    fn findings_terms(reply: &Value) -> Vec<String> {
        reply["result"]["structuredContent"]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["term"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn hosted_ignores_personal_rows() {
        let config = example_config();
        let personal = config.path().join("personal");
        std::fs::create_dir_all(&personal).unwrap();
        std::fs::write(
            personal.join("terms.csv"),
            "term,regex,gloss,action,source\ndeep dive,,,keep,test 2026-12-08\n",
        )
        .unwrap();
        let state = tempfile::tempdir().unwrap();
        let arguments = json!({"text": "We need a deep dive.\n", "format": "md", "language": "en"});
        let local = call_tool(Mode::Local, config.path(), state.path(), "check_text", arguments.clone());
        assert!(!findings_terms(&local).contains(&"deep dive".to_string()));
        let hosted = call_tool(Mode::Hosted, config.path(), state.path(), "check_text", arguments);
        assert!(findings_terms(&hosted).contains(&"deep dive".to_string()));
    }

    #[test]
    fn hosted_writes_no_record() {
        let config = example_config();
        let state = tempfile::tempdir().unwrap();
        let reply = call_tool(
            Mode::Hosted,
            config.path(),
            state.path(),
            "check_text",
            json!({"text": "We need a deep dive.\n", "format": "md", "language": "en"}),
        );
        assert!(findings_terms(&reply).contains(&"deep dive".to_string()));
        assert_eq!(std::fs::read_dir(state.path()).unwrap().count(), 0);
    }

    #[test]
    fn hosted_initialize_sends_the_hosted_instructions() {
        let config = example_config();
        let state = tempfile::tempdir().unwrap();
        let hosted = call(Mode::Hosted, config.path(), state.path(), "initialize", json!({}));
        assert_eq!(hosted["result"]["instructions"], HOSTED_INSTRUCTIONS);
        let local = call(Mode::Local, config.path(), state.path(), "initialize", json!({}));
        assert_eq!(local["result"]["instructions"], INSTRUCTIONS);
    }

    #[test]
    fn hosted_prompt_takes_only_packs_and_language() {
        let config = example_config();
        let state = tempfile::tempdir().unwrap();
        let list = call(Mode::Hosted, config.path(), state.path(), "prompts/list", json!({}));
        let arguments = list["result"]["prompts"][0]["arguments"].as_array().unwrap();
        let names: Vec<&str> = arguments.iter().map(|a| a["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["packs", "language"]);
        let get = call(
            Mode::Hosted,
            config.path(),
            state.path(),
            "prompts/get",
            json!({"name": "golden_apple", "arguments": {"reader": "x"}}),
        );
        assert_eq!(get["error"]["code"], -32602);
        assert!(get["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown argument: reader"));
    }

    #[test]
    fn hosted_unknown_pack_does_not_name_the_server_s_files() {
        let config = example_config();
        let state = tempfile::tempdir().unwrap();
        let file = config.path().join("config.toml").display().to_string();
        let want = "unknown pack `nope`; no packs chosen by name in this server's packs";
        let check = json!({"text": "We need a deep dive.\n", "format": "md", "language": "en", "packs": "nope"});
        let hosted = call_tool(Mode::Hosted, config.path(), state.path(), "check_text", check.clone());
        assert_eq!(hosted["result"]["isError"], true, "{hosted}");
        assert_eq!(hosted["result"]["content"][0]["text"], want, "{hosted}");
        let guide = call_tool(
            Mode::Hosted,
            config.path(),
            state.path(),
            "writing_guide",
            json!({"packs": "nope", "language": "en"}),
        );
        assert_eq!(guide["result"]["content"][0]["text"], want, "{guide}");
        let prompt = call(
            Mode::Hosted,
            config.path(),
            state.path(),
            "prompts/get",
            json!({"name": "golden_apple", "arguments": {"packs": "nope"}}),
        );
        assert_eq!(prompt["error"]["message"], want, "{prompt}");
        // The local server names the file, which is the user's own.
        let local = call_tool(Mode::Local, config.path(), state.path(), "check_text", check);
        let text = local["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(&format!("no packs chosen by name in {file}")), "{text}");
    }

    #[test]
    fn hosted_guide_has_no_personal_row_step() {
        let config = example_config();
        let state = tempfile::tempdir().unwrap();
        let text = |mode| {
            let reply = call_tool(mode, config.path(), state.path(), "writing_guide", json!({"language": "en"}));
            reply["result"]["content"][0]["text"].as_str().unwrap().to_string()
        };
        assert!(!text(Mode::Hosted).contains("add_personal_row"));
        assert!(text(Mode::Local).contains("add_personal_row"));
    }
}
