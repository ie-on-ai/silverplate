//! `silverplate mcp`: newline-delimited JSON-RPC over stdin/stdout.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tempfile::TempDir;

mod common;

const BIN: &str = env!("CARGO_BIN_EXE_silverplate");

/// The variables that switch the lists to the packs repo.
const PACKS_VARS: [&str; 5] = [
    "SILVERPLATE_PACKS_URL",
    "SILVERPLATE_PACKS_TOKEN",
    "SILVERPLATE_PACKS_OFFLINE",
    "SILVERPLATE_CACHE_DIR",
    "SILVERPLATE_CURL",
];

/// Local mode whatever the shell running the tests has set.
fn without_packs_vars(c: &mut Command) -> &mut Command {
    for var in PACKS_VARS {
        c.env_remove(var);
    }
    c
}

struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Result<Value, String>>,
    /// What the server wrote to stderr.
    stderr: tempfile::NamedTempFile,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(home: &Path) -> Server {
        let mut command = Command::new(BIN);
        // Recording on whatever the shell running the tests has set: tests read the record.
        without_packs_vars(&mut command)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("HOME", home)
            .env_remove("SILVERPLATE_RECORD")
            .env_remove("SILVERPLATE_MODEL");
        Server::spawn(command)
    }

    /// A server whose word lists come from `lists` (`mcp --lists-dir`), with `home` as in `start`.
    fn start_with_lists(home: &Path, lists: &Path) -> Server {
        Server::spawn_with(Server::lists_command(home), &[
            std::ffi::OsString::from("--lists-dir"),
            lists.as_os_str().to_os_string(),
        ])
    }

    /// The command of `start`, before `mcp` and its arguments are added.
    fn lists_command(home: &Path) -> Command {
        let mut command = Command::new(BIN);
        without_packs_vars(&mut command)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("HOME", home)
            .env_remove("SILVERPLATE_RECORD")
            .env_remove("SILVERPLATE_MODEL");
        command
    }

    fn spawn(command: Command) -> Server {
        Server::spawn_with(command, &[])
    }

    /// Runs `mcp` followed by `extra`.
    fn spawn_with(mut command: Command, extra: &[std::ffi::OsString]) -> Server {
        let stderr = tempfile::NamedTempFile::new().unwrap();
        let mut child = common::spawn_retrying(
            command
                .arg("mcp")
                .args(extra)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(stderr.reopen().unwrap()),
        );
        let stdin = child.stdin.take();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in out.lines() {
                let Ok(line) = line else { return };
                // Every stdout line must be one JSON-RPC 2.0 message.
                let parsed = serde_json::from_str::<Value>(&line)
                    .map_err(|e| format!("not JSON: {line:?}: {e}"))
                    .and_then(|v| {
                        if v["jsonrpc"] == "2.0" {
                            Ok(v)
                        } else {
                            Err(format!("not JSON-RPC 2.0: {line:?}"))
                        }
                    });
                if tx.send(parsed).is_err() {
                    return;
                }
            }
        });
        Server {
            child,
            stdin,
            lines,
            stderr,
        }
    }

    /// Everything the server has written to stderr so far.
    fn stderr_text(&self) -> String {
        fs::read_to_string(self.stderr.path()).unwrap_or_default()
    }

    fn write_line(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
    }

    /// The next stdout message, or panic after 120 seconds or on a non-MCP line. (A test build
    /// checking 2 MB of text took over 30 seconds on a GitHub-hosted Intel Mac.)
    fn next(&self) -> Value {
        self.lines
            .recv_timeout(Duration::from_secs(120))
            .expect("no message within 120 seconds")
            .unwrap_or_else(|e| panic!("{e}"))
    }

    fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.write_line(&msg.to_string());
        let reply = self.next();
        assert_eq!(reply["id"], id, "reply to {method}: {reply}");
        reply
    }

    fn notify(&mut self, method: &str, params: Value) {
        let msg = json!({"jsonrpc": "2.0", "method": method, "params": params});
        self.write_line(&msg.to_string());
    }

    fn initialize(&mut self, version: &str) -> Value {
        let reply = self.request(
            1,
            "initialize",
            json!({"protocolVersion": version, "capabilities": {},
                   "clientInfo": {"name": "test", "version": "0"}}),
        );
        self.notify("notifications/initialized", json!({}));
        reply
    }
}

/// Starting a server from the temp copy of the program.
trait StartFrom {
    fn start(&self, home: &Path) -> Server;
    fn start_with_handover(&self, home: &Path, handover: Option<String>) -> Server;
    fn start_with_lists(&self, home: &Path, lists: &Path) -> Server;
}

#[cfg(unix)]
impl StartFrom for common::TempProgram {
    fn start(&self, home: &Path) -> Server {
        self.start_with_handover(home, None)
    }

    fn start_with_lists(&self, home: &Path, lists: &Path) -> Server {
        let mut command = Command::new(self.path());
        without_packs_vars(&mut command)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("HOME", home)
            .env_remove("SILVERPLATE_RECORD")
            .env_remove("SILVERPLATE_MODEL")
            .env_remove("SILVERPLATE_HANDOVER");
        Server::spawn_with(command, &[
            std::ffi::OsString::from("--lists-dir"),
            lists.as_os_str().to_os_string(),
        ])
    }

    fn start_with_handover(&self, home: &Path, handover: Option<String>) -> Server {
        let mut command = Command::new(self.path());
        without_packs_vars(&mut command)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("HOME", home)
            .env_remove("SILVERPLATE_RECORD")
            .env_remove("SILVERPLATE_MODEL")
            .env_remove("SILVERPLATE_HANDOVER");
        if let Some(handover) = handover {
            command.env("SILVERPLATE_HANDOVER", handover);
        }
        Server::spawn(command)
    }
}

const LIST_CHANGED: [&str; 2] = [
    "notifications/tools/list_changed",
    "notifications/prompts/list_changed",
];

fn request_line(id: u64, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}

fn expect_list_changed(s: &Server) {
    for method in LIST_CHANGED {
        let note = s.next();
        assert_eq!(note["method"], method, "{note}");
        assert!(note.get("id").is_none(), "{note}");
    }
}

fn check_text_params(id: u64) -> (u64, Value) {
    (id, json!({"name": "check_text", "arguments": {"text": "hello"}}))
}

#[test]
fn initialize_advertises_list_changed() {
    let home = TempDir::new().unwrap();
    let mut s = Server::start(home.path());
    let init = s.initialize("2025-06-18");
    assert_eq!(
        init["result"]["capabilities"],
        json!({"tools": {"listChanged": true}, "prompts": {"listChanged": true}})
    );
}

#[cfg(unix)]
#[test]
fn a_replaced_program_takes_over_and_says_the_lists_changed() {
    let home = TempDir::new().unwrap();
    let program = common::TempProgram::new(BIN);
    let mut s = program.start(home.path());
    s.initialize("2025-06-18");
    let marker = home.path().join("marker");
    program.replace_with_marking_script(&marker);
    s.write_line(&request_line(2, "tools/list", json!({})));
    expect_list_changed(&s);
    let reply = s.next();
    assert_eq!(reply["id"], 2, "{reply}");
    assert!(reply["result"]["tools"].is_array(), "{reply}");
    let (id, params) = check_text_params(3);
    let reply = s.request(id, "tools/call", params);
    assert!(reply["result"].is_object(), "{reply}");
    assert_eq!(s.stderr_text(), "");
    let marked = fs::read_to_string(&marker).unwrap_or_default();
    assert!(marked.lines().any(|l| l.trim() == "mcp"), "the new program was never started: {marked:?}");
}

#[cfg(unix)]
#[test]
fn a_process_born_from_an_old_handover_swaps_again() {
    let home = TempDir::new().unwrap();
    let program = common::TempProgram::new(BIN);
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - 58;
    let handover = json!({"v": 1, "at": at, "initialized": true, "unread": ""}).to_string();
    let mut s = program.start_with_handover(home.path(), Some(handover));
    expect_list_changed(&s);
    // Born 58 s after the hand-over's time; the minute passes while it runs.
    thread::sleep(Duration::from_millis(3200));
    program.replace_with_copy();
    s.write_line(&request_line(2, "ping", json!({})));
    expect_list_changed(&s);
    assert_eq!(s.next()["id"], 2);
}

#[cfg(unix)]
#[test]
fn a_large_pending_line_is_served_by_the_old_program_and_the_swap_waits() {
    let home = TempDir::new().unwrap();
    let program = common::TempProgram::new(BIN);
    let mut s = program.start(home.path());
    s.initialize("2025-06-18");
    program.replace_with_copy();
    let text = "plain words ".repeat(9000);
    let reply = s.request(2, "tools/call", json!({"name": "check_text", "arguments": {"text": text}}));
    assert!(reply["result"].is_object(), "{reply}");
    // The next, small line is where the swap happens.
    s.write_line(&request_line(3, "ping", json!({})));
    expect_list_changed(&s);
    assert_eq!(s.next()["id"], 3);
    assert_eq!(s.stderr_text(), "");
}

#[cfg(unix)]
#[test]
fn the_lists_folder_is_kept_across_a_swap() {
    let home = TempDir::new().unwrap();
    let lists = lists_folder::lists_folder(home.path());
    let program = common::TempProgram::new(BIN);
    let mut s = program.start_with_lists(home.path(), &lists);
    s.initialize("2025-11-25");
    program.replace_with_copy();
    s.write_line(&request_line(2, "ping", json!({})));
    expect_list_changed(&s);
    assert_eq!(s.next()["id"], 2);
    // 플릿 is listed only in the lists folder.
    let reply = s.request(3, "tools/call", json!({"name": "check_text", "arguments": {"text": "플릿 점검\n"}}));
    assert_eq!(reply["result"]["structuredContent"]["findings"][0]["term"], "플릿", "{reply}");
}

#[cfg(unix)]
#[test]
fn no_swap_while_the_lists_folder_is_incomplete() {
    let home = TempDir::new().unwrap();
    let lists = lists_folder::lists_folder(home.path());
    let program = common::TempProgram::new(BIN);
    let mut s = program.start_with_lists(home.path(), &lists);
    s.initialize("2025-11-25");
    // An install still writing the folder: the new program would refuse to start.
    let config = lists.join("config.toml");
    let aside = lists.join("config.toml.aside");
    std::fs::rename(&config, &aside).unwrap();
    program.replace_with_copy();
    let reply = s.request(2, "ping", json!({}));
    assert_eq!(reply["id"], 2, "{reply}");
    assert!(reply.get("method").is_none(), "{reply}");
    // Once the folder is whole again, the swap happens.
    std::fs::rename(&aside, &config).unwrap();
    s.write_line(&request_line(3, "ping", json!({})));
    expect_list_changed(&s);
    assert_eq!(s.next()["id"], 3);
}

#[cfg(unix)]
#[test]
fn a_partial_last_line_is_handled_at_end_of_input() {
    let home = TempDir::new().unwrap();
    let program = common::TempProgram::new(BIN);
    let mut s = program.start(home.path());
    s.initialize("2025-06-18");
    program.replace_with_copy();
    let bytes = format!("{}\n{{\"jsonrpc\"", request_line(2, "ping", json!({})));
    s.stdin.as_mut().unwrap().write_all(bytes.as_bytes()).unwrap();
    s.stdin.as_mut().unwrap().flush().unwrap();
    s.stdin = None;
    expect_list_changed(&s);
    assert_eq!(s.next()["id"], 2);
    assert_eq!(s.next()["error"]["code"], -32700);
    let start = Instant::now();
    loop {
        if let Some(status) = s.child.try_wait().unwrap() {
            assert!(status.success(), "{status}");
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "did not exit");
        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(unix)]
#[test]
fn pipelined_requests_survive_a_swap() {
    let home = TempDir::new().unwrap();
    let program = common::TempProgram::new(BIN);
    let mut s = program.start(home.path());
    s.initialize("2025-06-18");
    program.replace_with_copy();
    let both = format!(
        "{}\n{}\n",
        request_line(2, "ping", json!({})),
        request_line(3, "tools/list", json!({}))
    );
    s.stdin.as_mut().unwrap().write_all(both.as_bytes()).unwrap();
    s.stdin.as_mut().unwrap().flush().unwrap();
    expect_list_changed(&s);
    assert_eq!(s.next()["id"], 2);
    assert_eq!(s.next()["id"], 3);
    // Nothing else is queued: the next request gets the next reply.
    assert_eq!(s.request(4, "ping", json!({}))["id"], 4);
}

#[cfg(unix)]
#[test]
fn a_broken_replacement_is_ignored() {
    let home = TempDir::new().unwrap();
    let program = common::TempProgram::new(BIN);
    let mut s = program.start(home.path());
    s.initialize("2025-06-18");
    program.replace_with_broken();
    // `request` fails on any notification: it asserts the reply id.
    assert_eq!(s.request(2, "ping", json!({}))["id"], 2);
    assert_eq!(s.request(3, "tools/list", json!({}))["id"], 3);
    assert_eq!(s.stderr_text(), "");
}

#[cfg(unix)]
#[test]
fn no_second_swap_within_a_minute() {
    let home = TempDir::new().unwrap();
    let program = common::TempProgram::new(BIN);
    let mut s = program.start(home.path());
    s.initialize("2025-06-18");
    program.replace_with_copy();
    s.write_line(&request_line(2, "ping", json!({})));
    expect_list_changed(&s);
    assert_eq!(s.next()["id"], 2);
    program.replace_with_copy();
    // Any notification here would fail the id assertion.
    assert_eq!(s.request(3, "ping", json!({}))["id"], 3);
    assert_eq!(s.request(4, "ping", json!({}))["id"], 4);
}

#[cfg(unix)]
#[test]
fn a_swap_before_initialize_sends_no_notifications() {
    let home = TempDir::new().unwrap();
    let program = common::TempProgram::new(BIN);
    let mut s = program.start(home.path());
    program.replace_with_copy();
    let init = s.initialize("2025-06-18");
    assert_eq!(init["id"], 1);
    assert_eq!(s.request(2, "ping", json!({}))["id"], 2);
}

#[cfg(unix)]
#[test]
fn a_non_utf8_line_survives_a_swap() {
    let home = TempDir::new().unwrap();
    let program = common::TempProgram::new(BIN);
    let mut s = program.start(home.path());
    s.initialize("2025-06-18");
    program.replace_with_copy();
    let mut bytes = b"\xff\xfe not json\n".to_vec();
    bytes.extend_from_slice(request_line(2, "ping", json!({})).as_bytes());
    bytes.push(b'\n');
    s.stdin.as_mut().unwrap().write_all(&bytes).unwrap();
    s.stdin.as_mut().unwrap().flush().unwrap();
    expect_list_changed(&s);
    let error = s.next();
    assert_eq!(error["error"]["code"], -32700, "{error}");
    assert_eq!(s.next()["id"], 2);
}

#[test]
fn runtime_match_failure_is_a_tool_error() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    fs::write(common::at(home.path(), ".config/silverplate/packs/demo/terms.csv"),
        "term,regex,gloss,action\nprobe,^(a|aa)+\\1$,plain,replace\n").unwrap();
    let mut s = Server::start(home.path());
    s.initialize("2025-06-18");
    let reply = s.request(2, "tools/call", json!({"name":"check_text",
        "arguments":{"text":format!("{}!", "a".repeat(40))}}));
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    assert!(reply["result"]["structuredContent"].is_null(), "{reply}");
    assert!(reply.to_string().contains("probe"));
}

#[test]
fn initialize_and_list_tools() {
    let home = TempDir::new().unwrap();
    let mut server = Server::start(home.path());
    let init = server.initialize("2025-06-18");
    let result = &init["result"];
    assert_eq!(result["protocolVersion"], "2025-06-18");
    assert_eq!(result["serverInfo"]["name"], "silverplate");
    assert_eq!(result["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(result["capabilities"]["tools"].is_object());
    let instructions = result["instructions"].as_str().unwrap();
    for kind in [
        "replace",
        "unexplained",
        "markdown-leak",
        "markup",
        "skip-marker",
        "writing_guide",
    ] {
        assert!(instructions.contains(kind), "instructions lack {kind}");
    }

    let list = server.request(2, "tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "check_text",
            "check_file",
            "list_readers",
            "writing_guide",
            "suggest_term",
            "add_personal_row",
            "list_personal_rows",
            "remove_personal_row",
            "record_summary",
            "list_packs",
            "scan_voice"
        ]
    );
    let add_row = &tools[5]["inputSchema"]["properties"];
    assert!(add_row["pack"]["description"].as_str().unwrap().contains("Give reader, all or pack."));
    assert!(add_row["pack_name"].is_object(), "{add_row}");
    assert!(tools[6]["inputSchema"]["properties"]["pack"].is_object());
    assert!(tools[7]["inputSchema"]["properties"]["pack"].is_object());
    assert_eq!(tools[9]["inputSchema"]["properties"], json!({}));
    assert!(instructions.contains("list_packs shows them"));
    for tool in &tools[..2] {
        assert!(
            tool["inputSchema"]["properties"]["packs"]["description"]
                .as_str()
                .unwrap()
                .contains("the writer's own packs. Call list_packs to see both."),
            "{tool}"
        );
    }
    for tool in tools {
        assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{tool}");
        assert_eq!(
            tool["annotations"]["readOnlyHint"],
            !["suggest_term", "add_personal_row", "remove_personal_row"]
                .contains(&tool["name"].as_str().unwrap())
        );
    }
    let suggest = &tools[4];
    assert_eq!(suggest["annotations"]["destructiveHint"], false);
    assert_eq!(suggest["annotations"]["idempotentHint"], false);
    assert_eq!(suggest["annotations"]["openWorldHint"], true);
    assert_eq!(
        suggest["inputSchema"]["required"],
        json!(["word", "kind", "sentence"])
    );
    assert_eq!(
        suggest["inputSchema"]["properties"]["kind"]["enum"],
        json!(["replace", "explain", "keep"])
    );
    assert_eq!(
        suggest["outputSchema"]["required"],
        json!(["active"])
    );
    assert!(suggest["description"]
        .as_str()
        .unwrap()
        .contains("Ask the colleague"));
    assert!(instructions.contains(
        "To propose a word, ask the user first, then use suggest_term: with a packs repo \
configured it sends a suggestion and changes nothing until it is accepted; with none on this \
computer it adds a personal row that is live at once. When the user disagrees with a finding, \
preview a personal row with add_personal_row and add it only after their yes."
    ));
    assert!(!instructions.contains("it never changes the active lists"));
    assert!(suggest["description"].as_str().unwrap().contains(
        "With a packs repo configured, it never changes the active lists: the word stays inactive until the suggestion is accepted."
    ));
    assert!(suggest["description"]
        .as_str()
        .unwrap()
        .ends_with("With no packs repo configured on this computer, it adds a personal row instead, live at once, so ask the writer first."));
    let add = &tools[5];
    assert_eq!(add["annotations"]["openWorldHint"], false);
    assert_eq!(add["inputSchema"]["required"], json!(["term", "kind"]));
    assert_eq!(add["inputSchema"]["properties"]["write"]["type"], "boolean");
    assert_eq!(add["inputSchema"]["properties"]["all"]["type"], "boolean");
    assert!(add["description"].as_str().unwrap().starts_with(
        "Add a personal row: the writer's own correction, live at once for the scope given."
    ));
    assert_eq!(tools[8]["description"],
        "What happened to the findings: per pack and rule, how many fired, were fixed, were overridden or are still there. No text of any draft is kept.");
    for tool in [&tools[6], &tools[8]] {
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
    }
    assert_eq!(tools[7]["annotations"]["readOnlyHint"], false);
    // Taking a row back removes it; adding one only adds.
    assert_eq!(tools[5]["annotations"]["destructiveHint"], false);
    assert_eq!(tools[7]["annotations"]["destructiveHint"], true);
    for name in ["check_text", "check_file", "add_personal_row"] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        let document = &tool["inputSchema"]["properties"]["document"];
        assert_eq!(document["type"], "string");
        assert!(
            document["description"]
                .as_str()
                .unwrap()
                .contains("tell what happened to each finding"),
            "{document}"
        );
    }
    for tool in &tools[..2] {
        assert_eq!(
            tool["outputSchema"]["required"],
            json!(["clean", "findings"])
        );
        assert_eq!(
            tool["inputSchema"]["properties"]["reader"]["type"],
            "string"
        );
        assert!(tool["inputSchema"]["properties"]["reader"]["description"]
            .as_str()
            .unwrap()
            .contains("list_readers"));
    }
    for tool in &tools[..2] {
        for key in ["packs", "language"] {
            assert_eq!(tool["inputSchema"]["properties"][key]["type"], "string", "{key}");
            assert!(tool["inputSchema"]["properties"][key]["description"].is_string());
        }
        assert_eq!(tool["inputSchema"]["properties"]["language"]["enum"], json!(["ko", "en"]));
    }
    assert_eq!(tools[2]["inputSchema"]["properties"], json!({}));
    assert!(tools[2]["inputSchema"].get("required").is_none());
    assert_eq!(tools[2]["outputSchema"]["required"], json!(["readers"]));
    assert_eq!(
        tools[3]["inputSchema"]["properties"]["reader"]["type"],
        "string"
    );
    for key in ["packs", "language", "project_dir"] {
        assert_eq!(
            tools[3]["inputSchema"]["properties"][key]["type"],
            "string",
            "{key}"
        );
    }
    // The whole folder file applies to the guide, and a broken one fails it.
    let folder = tools[3]["inputSchema"]["properties"]["project_dir"]["description"]
        .as_str()
        .unwrap();
    for part in ["terms", ".jargon-terms.csv", "default_packs = false", "chosen_packs", "fails"] {
        assert!(folder.contains(part), "{part}: {folder}");
    }
    assert_eq!(
        tools[3]["outputSchema"]["required"],
        json!(["guide", "warnings"])
    );
    assert_eq!(tools[0]["inputSchema"]["required"], json!(["text"]));
    assert_eq!(tools[1]["inputSchema"]["required"], json!(["path"]));
}

#[test]
fn an_unknown_protocol_version_gets_the_newest() {
    let home = TempDir::new().unwrap();
    let mut server = Server::start(home.path());
    let init = server.initialize("1999-01-01");
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
}

#[test]
fn ping_and_unknown_methods() {
    let home = TempDir::new().unwrap();
    let mut server = Server::start(home.path());
    server.initialize("2025-11-25");
    assert_eq!(server.request(2, "ping", json!({}))["result"], json!({}));
    assert_eq!(
        server.request(3, "resources/list", json!({}))["error"]["code"],
        -32601
    );
}

#[test]
fn a_newer_client_probe_gets_method_not_found() {
    // Clients that speak both protocol eras probe with server/discover and fall
    // back to `initialize` on any error that is not a modern one.
    let home = TempDir::new().unwrap();
    let mut server = Server::start(home.path());
    let reply = server.request(1, "server/discover", json!({}));
    assert_eq!(reply["error"]["code"], -32601);
    assert_eq!(
        server.initialize("2025-11-25")["result"]["serverInfo"]["name"],
        "silverplate"
    );
}

#[test]
fn a_bad_line_gets_an_error_and_the_server_keeps_going() {
    let home = TempDir::new().unwrap();
    let mut server = Server::start(home.path());
    server.write_line("not json");
    let reply = server.next();
    assert_eq!(reply["error"]["code"], -32700);
    assert_eq!(reply["id"], Value::Null);
    server.write_line("[1,2]");
    assert_eq!(server.next()["error"]["code"], -32600);
    assert_eq!(server.request(7, "ping", json!({}))["result"], json!({}));
}

#[test]
fn closing_stdin_ends_the_server() {
    let home = TempDir::new().unwrap();
    let mut server = Server::start(home.path());
    server.initialize("2025-11-25");
    drop(server.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        if let Some(status) = server.child.try_wait().unwrap() {
            assert!(status.success(), "exit status {status}");
            return;
        }
        assert!(
            Instant::now() < deadline,
            "server still running after stdin closed"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn unknown_tools_are_protocol_errors() {
    let home = TempDir::new().unwrap();
    let mut server = Server::start(home.path());
    server.initialize("2025-11-25");
    let reply = server.request(2, "tools/call", json!({"name": "nope", "arguments": {}}));
    assert_eq!(reply["error"]["code"], -32602);
}

// ---- the two tools ----------------------------------------------------------

const DEMO_CSV: &str = "term,regex,gloss,action,source\n\
플릿,플릿|함대,전장비,replace,review 2026-01\n\
커밋,,,explain,review 2026-01\n";
const PROJECT_CSV: &str =
    "term,regex,gloss,action\n사내약어,,,explain\n플릿,플릿|함대,전장비,replace\n";

#[test]
fn in_local_mode_suggest_term_writes_a_personal_row() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let args = json!({"word": "플릿", "kind": "keep", "sentence": "플릿 문장"});
    let r = result(&mut server, "suggest_term", args);
    assert!(r.get("isError").is_none(), "{r}");
    let file = common::at(home.path(), ".config/silverplate/personal/terms.csv");
    assert_eq!(
        r["content"][0]["text"],
        format!(
            "Added a personal row, live now: keep 플릿 (all writing) in {}. No packs repo is \
configured on this computer, so nothing was sent.",
            file.display()
        )
    );
    assert_eq!(
        r["structuredContent"],
        json!({"active": true, "path": file.display().to_string()})
    );
    let rows = fs::read_to_string(&file).unwrap();
    assert!(rows.contains("플릿") && rows.contains("personal "), "{rows}");
    // The sentence goes to the record only.
    let lines = record_lines(home.path());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["type"], "personal_add");
    assert_eq!(lines[0]["sentence"], "플릿 문장");
    assert!(!r.to_string().contains("플릿 문장"));
    // It is live: the next check no longer flags the term.
    let checked = result(&mut server, "check_text", json!({"text": "플릿 전체\n"}));
    assert_eq!(checked["structuredContent"]["clean"], true, "{checked}");
}

#[test]
fn suggest_term_in_local_mode_with_a_reader_and_a_wording() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    demo_reader(home.path(), "cio", "CIO", "term,regex,gloss,action\n");
    let mut server = started(home.path());
    let args = json!({"word": "커밋", "kind": "replace", "plain": "저장", "sentence": "s",
                      "reader": "cio", "suggested_by": "Ann"});
    let r = result(&mut server, "suggest_term", args);
    assert!(r["content"][0]["text"].as_str().unwrap().contains("(reader cio)"), "{r}");
    let file = common::at(home.path(), ".config/silverplate/personal/readers/cio.csv");
    let rows = fs::read_to_string(file).unwrap();
    assert!(rows.contains("저장") && rows.contains("Ann "), "{rows}");
    let args = json!({"word": "커밋", "kind": "keep", "sentence": "s", "reader": "nobody"});
    let text = tool_error(&mut server, "suggest_term", args);
    assert!(text.contains("unknown reader `nobody`"), "{text}");
}

#[test]
fn check_text_records_the_model_argument() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    result(&mut server, "check_text", json!({"text": "플릿 전체\n", "model": "Claude-Opus-5-5"}));
    let lines = record_lines(home.path());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["model"], "claude-opus-5-5");
    assert!(lines[0]["chars"].is_u64(), "{lines:?}");
}

#[test]
fn check_file_records_the_model_argument() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let file = home.path().join("a.md");
    fs::write(&file, "플릿 전체\n").unwrap();
    result(
        &mut server,
        "check_file",
        json!({"path": file.to_str().unwrap(), "model": "Claude-Opus-5-5"}),
    );
    let lines = record_lines(home.path());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["model"], "claude-opus-5-5");
}

#[test]
fn the_server_environment_model_is_used_when_the_call_gives_none() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut command = Server::lists_command(home.path());
    command.env("SILVERPLATE_MODEL", "m-env");
    let mut server = Server::spawn(command);
    server.initialize("2025-11-25");
    result(&mut server, "check_text", json!({"text": "플릿 하나\n"}));
    result(&mut server, "check_text", json!({"text": "플릿 둘\n", "model": "m-arg"}));
    let lines = record_lines(home.path());
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[0]["model"], "m-env");
    assert_eq!(lines[1]["model"], "m-arg");
}

#[test]
fn the_check_tools_list_a_model_argument() {
    let home = TempDir::new().unwrap();
    let mut server = started(home.path());
    let list = server.request(2, "tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    for name in ["check_text", "check_file"] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        let model = &tool["inputSchema"]["properties"]["model"];
        assert_eq!(model["type"], "string", "{name}: {tool}");
        let required = tool["inputSchema"]["required"].as_array().unwrap();
        assert!(!required.iter().any(|r| r == "model"), "{name}: {required:?}");
    }
}

/// The lines of the record under `home`.
fn record_lines(home: &Path) -> Vec<Value> {
    let path = common::at(home, "state/silverplate/record.jsonl");
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn check_file_and_check_text_record_with_via_mcp() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let file = home.path().join("a.md");
    fs::write(&file, "플릿 전체\n").unwrap();
    result(&mut server, "check_file", json!({"path": file.to_str().unwrap()}));
    result(&mut server, "check_text", json!({"text": "플릿 하나\n", "document": "notes/a.md"}));
    result(
        &mut server,
        "check_file",
        json!({"path": file.to_str().unwrap(), "document": "notes/a.md"}),
    );
    result(&mut server, "check_text", json!({"text": "플릿 둘\n"}));
    let lines = record_lines(home.path());
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(lines.iter().all(|l| l["type"] == "check" && l["via"] == "mcp"));
    assert!(lines[0]["doc"].is_string());
    assert_ne!(lines[0]["doc"], lines[1]["doc"]);
    // check_file given the same document name uses the same key as check_text.
    assert_eq!(lines[1]["doc"], lines[2]["doc"]);
    assert!(lines[3]["doc"].is_null());
    assert!(!fs::read_to_string(common::at(home.path(), "state/silverplate/record.jsonl"))
        .unwrap()
        .contains("플릿 하나"));
}

#[test]
fn a_record_failure_is_a_warning_and_the_check_still_answers() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    // The state folder is a file, so nothing can be written under it.
    fs::write(home.path().join("state"), "not a folder").unwrap();
    let mut server = started(home.path());
    let r = result(&mut server, "check_text", json!({"text": "플릿 전체\n"}));
    assert!(r.get("isError").is_none(), "{r}");
    assert_eq!(r["structuredContent"]["clean"], false);
    let warnings = r["structuredContent"]["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("record")), "{r}");
    assert!(r["content"][0]["text"].as_str().unwrap().contains("warning: record"), "{r}");
}

#[test]
fn add_personal_row_previews_then_writes() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let text = "플릿 전체\n플릿 둘\n";
    let args = json!({"term": "플릿", "kind": "keep", "all": true, "preview_text": text});
    let r = result(&mut server, "add_personal_row", args);
    assert!(r.get("isError").is_none(), "{r}");
    assert_eq!(
        r["content"][0]["text"],
        "preview: 2 findings of \"플릿\" in <text> would be removed"
    );
    assert_eq!(r["structuredContent"]["written"], false);
    assert_eq!(r["structuredContent"]["before"], 2);
    assert_eq!(r["structuredContent"]["after"], 0);
    assert!(!common::at(home.path(), ".config/silverplate/personal/terms.csv").exists());
    assert!(record_lines(home.path()).is_empty());

    let args = json!({"term": "플릿", "kind": "keep", "all": true, "write": true,
                      "sentence": "민감한 문장", "document": "notes/a.md"});
    let r = result(&mut server, "add_personal_row", args);
    assert!(r.get("isError").is_none(), "{r}");
    let file = common::at(home.path(), ".config/silverplate/personal/terms.csv");
    assert_eq!(
        r["content"][0]["text"],
        format!("added to {}: keep 플릿 (all writing)", file.display())
    );
    assert_eq!(r["structuredContent"]["written"], true);
    assert_eq!(r["structuredContent"]["scope"], "all");
    assert_eq!(r["structuredContent"]["path"], file.display().to_string());
    assert!(!r.to_string().contains("민감한 문장"));
    let lines = record_lines(home.path());
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["type"], "personal_add");
    assert_eq!(lines[0]["scope"], "all");
    assert_eq!(lines[0]["sentence"], "민감한 문장");
    assert!(lines[0]["doc"].is_string());
    let checked = result(&mut server, "check_text", json!({"text": text}));
    assert_eq!(checked["structuredContent"]["clean"], true, "{checked}");
}

#[test]
fn add_personal_row_with_a_preview_file_and_a_wording() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let file = home.path().join("d.md");
    fs::write(&file, "플릿 전체\n").unwrap();
    let mut server = started(home.path());
    let args = json!({"term": "플릿", "kind": "replace", "plain": "전체 장비", "all": true,
                      "preview_path": file.to_str().unwrap()});
    let r = result(&mut server, "add_personal_row", args);
    let text = r["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("would suggest \"전체 장비\" instead"), "{text}");
    let args = json!({"term": "플릿", "kind": "replace", "all": true, "write": true});
    let text = tool_error(&mut server, "add_personal_row", args);
    assert!(text.contains("plain"), "{text}");
}

#[test]
fn add_personal_row_needs_reader_or_all() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let args = json!({"term": "플릿", "kind": "keep", "write": true});
    assert_eq!(tool_error(&mut server, "add_personal_row", args), "give reader, all or pack");
    let args = json!({"term": "플릿", "kind": "keep", "write": true, "all": true, "reader": "x"});
    assert_eq!(tool_error(&mut server, "add_personal_row", args), "give reader, all or pack");
    let args = json!({"term": "플릿", "kind": "keep", "all": true});
    assert_eq!(
        tool_error(&mut server, "add_personal_row", args),
        "give preview_path or preview_text to preview, or write: true to add"
    );
    let args = json!({"term": "플릿", "kind": "keep", "all": false, "write": true});
    assert_eq!(tool_error(&mut server, "add_personal_row", args), "give reader, all or pack");
}

#[test]
fn list_and_remove_personal_rows() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    demo_reader(home.path(), "cio", "CIO", "term,regex,gloss,action\n");
    let mut server = started(home.path());
    let r = result(&mut server, "list_personal_rows", json!({}));
    assert!(r["content"][0]["text"].as_str().unwrap().starts_with("no personal rows yet"), "{r}");
    assert_eq!(r["structuredContent"]["rows"], json!([]));
    for args in [
        json!({"term": "플릿", "kind": "keep", "all": true, "write": true, "sentence": "비밀 문장"}),
        json!({"term": "커밋", "kind": "replace", "plain": "저장", "reader": "cio", "write": true}),
    ] {
        result(&mut server, "add_personal_row", args);
    }
    let r = result(&mut server, "list_personal_rows", json!({}));
    let text = r["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("all writing: keep 플릿 (personal "), "{text}");
    assert!(text.contains("reader cio: 커밋 → 저장 (personal "), "{text}");
    let rows = r["structuredContent"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        for key in ["term", "kind", "use", "scope", "source"] {
            assert!(row.get(key).is_some(), "{key}: {row}");
        }
        assert!(row.get("sentence").is_none());
    }
    assert!(!r.to_string().contains("비밀 문장"));
    let r = result(&mut server, "list_personal_rows", json!({"reader": "cio"}));
    assert_eq!(r["structuredContent"]["rows"].as_array().unwrap().len(), 1);
    let text = tool_error(&mut server, "list_personal_rows", json!({"reader": "nobody"}));
    assert!(text.contains("unknown reader"), "{text}");

    let text = tool_error(&mut server, "remove_personal_row", json!({"term": "플릿"}));
    assert_eq!(text, "give reader, all or pack");
    let r = result(&mut server, "remove_personal_row", json!({"term": "플릿", "all": true}));
    let file = common::at(home.path(), ".config/silverplate/personal/terms.csv");
    assert_eq!(
        r["content"][0]["text"],
        format!("removed from {}: 플릿", file.display())
    );
    let r = result(&mut server, "list_personal_rows", json!({}));
    assert_eq!(r["structuredContent"]["rows"].as_array().unwrap().len(), 1);
    let last = record_lines(home.path()).pop().unwrap();
    assert_eq!(last["type"], "personal_remove");
    assert_eq!(last["scope"], "all");
    // The personal folder holds only the rows; their lock is in the state folder.
    let dir = common::at(home.path(), ".config/silverplate/personal");
    let names = |d: &Path| {
        let mut n: Vec<String> = fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        n.sort();
        n
    };
    assert_eq!(names(&dir), ["readers", "terms.csv"]);
    assert_eq!(names(&dir.join("readers")), ["cio.csv"]);
    assert!(common::at(home.path(), "state/silverplate/personal.lock").is_file());
}

#[test]
fn personal_row_terms_are_trimmed() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let file = common::at(home.path(), ".config/silverplate/personal/terms.csv");
    let args = json!({"term": " 플릿 ", "kind": "keep", "all": true, "write": true});
    let r = result(&mut server, "add_personal_row", args);
    assert_eq!(
        r["content"][0]["text"],
        format!("added to {}: keep 플릿 (all writing)", file.display())
    );
    assert_eq!(r["structuredContent"]["term"], "플릿");
    let r = result(&mut server, "remove_personal_row", json!({"term": "플릿 ", "all": true}));
    assert_eq!(
        r["content"][0]["text"],
        format!("removed from {}: 플릿", file.display())
    );
    assert_eq!(r["structuredContent"]["term"], "플릿");
    let terms: Vec<Value> = record_lines(home.path()).iter().map(|l| l["term"].clone()).collect();
    assert_eq!(terms, [json!("플릿"), json!("플릿")]);
    let args = json!({"term": " ", "kind": "keep", "all": true, "write": true});
    assert_eq!(tool_error(&mut server, "add_personal_row", args), "the term is empty");
    let args = json!({"term": " ", "all": true});
    assert_eq!(tool_error(&mut server, "remove_personal_row", args), "the term is empty");
}

#[test]
fn record_summary_returns_text_and_numbers() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let r = result(&mut server, "record_summary", json!({}));
    assert!(r.get("isError").is_none(), "{r}");
    assert!(r["content"][0]["text"].as_str().unwrap().starts_with("no record yet: "), "{r}");
    result(&mut server, "check_text", json!({"text": "플릿 전체\n"}));
    let r = result(&mut server, "record_summary", json!({}));
    assert!(r["content"][0]["text"].as_str().unwrap().contains("AI apps 1"), "{r}");
    assert_eq!(r["structuredContent"]["checks"], 1);
    assert_eq!(r["structuredContent"]["ai_apps"], 1);
    let r = result(&mut server, "record_summary", json!({"since": "2020-01-01"}));
    assert_eq!(r["structuredContent"]["since"], "2020-01-01");
    let text = tool_error(&mut server, "record_summary", json!({"since": "yesterday"}));
    assert!(text.contains("since") && text.contains("YYYY-MM-DD"), "{text}");
}

/// `config.toml` and a `demo` pack under `home/.config/silverplate`.
fn demo_config(home: &Path) {
    let dir = common::at(home, ".config/silverplate");
    fs::create_dir_all(common::at(&dir, "packs/demo")).unwrap();
    fs::write(
        dir.join("config.toml"),
        "default_packs = [\"packs/demo\"]\n",
    )
    .unwrap();
    fs::write(
        common::at(&dir, "packs/demo/pack.toml"),
        "name = \"demo\"\nlists = [\"terms.csv\"]\ngreeting = \"hello!\"\nfarewell = \"bye!\"\n",
    )
    .unwrap();
    fs::write(common::at(&dir, "packs/demo/terms.csv"), DEMO_CSV).unwrap();
}

/// The reader `id` under `home/.config/silverplate/readers/`, with one list.
fn demo_reader(home: &Path, id: &str, display_name: &str, csv: &str) {
    let dir = common::at(home, ".config/silverplate/readers").join(id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("pack.toml"),
        format!("name = \"{id}\"\ndisplay_name = \"{display_name}\"\nlists = [\"terms.csv\"]\n"),
    )
    .unwrap();
    fs::write(dir.join("terms.csv"), csv).unwrap();
}

/// Like `demo_reader`, but the reader states `audience = "engineer"`.
fn engineer_reader(home: &Path, id: &str, display_name: &str, csv: &str) {
    let dir = common::at(home, ".config/silverplate/readers").join(id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("pack.toml"),
        format!(
            "name = \"{id}\"\ndisplay_name = \"{display_name}\"\naudience = \"engineer\"\n\
lists = [\"terms.csv\"]\n"
        ),
    )
    .unwrap();
    fs::write(dir.join("terms.csv"), csv).unwrap();
}

/// A project folder that opts out of the defaults and brings its own list.
fn project(root: &Path) -> PathBuf {
    let dir = root.join("proj");
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::write(
        dir.join(".silverplate.toml"),
        "default_packs = false\nterms = [\"t.csv\"]\n",
    )
    .unwrap();
    fs::write(dir.join("t.csv"), PROJECT_CSV).unwrap();
    dir
}

fn started(home: &Path) -> Server {
    let mut server = Server::start(home);
    server.initialize("2025-11-25");
    server
}

/// The whole `tools/call` reply.
fn call(server: &mut Server, tool: &str, arguments: Value) -> Value {
    server.request(
        9,
        "tools/call",
        json!({"name": tool, "arguments": arguments}),
    )
}

/// The `tools/call` result object; panics on a protocol error.
fn result(server: &mut Server, tool: &str, arguments: Value) -> Value {
    let reply = call(server, tool, arguments);
    assert!(reply.get("error").is_none(), "protocol error: {reply}");
    reply["result"].clone()
}

fn tool_error(server: &mut Server, tool: &str, arguments: Value) -> String {
    let r = result(server, tool, arguments);
    assert_eq!(r["isError"], true, "expected a tool error: {r}");
    assert!(r.get("structuredContent").is_none(), "{r}");
    r["content"][0]["text"].as_str().unwrap().to_string()
}

#[test]
fn check_text_finds_listed_words() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let reply = call(
        &mut server,
        "check_text",
        json!({"text": "# 현황\n\n플릿 전체에 커밋 3건\n"}),
    );
    let r = &reply["result"];
    assert_eq!(
        r["structuredContent"],
        json!({"clean": false, "findings": [
            {"file": "<text>", "where": 3, "kind": "replace", "term": "플릿", "gloss": "전장비"},
            {"file": "<text>", "where": 3, "kind": "unexplained", "term": "커밋", "gloss": ""}],
            "warnings": []})
    );
    assert_eq!(
        r["content"][0]["text"],
        "<text>:3: replace: 플릿 → 전장비\n<text>:3: unexplained: 커밋\n"
    );
    assert!(r.get("isError").is_none() || r["isError"] == false);
    let raw = reply.to_string();
    assert!(!raw.contains("hello!"), "a ritual reached stdout");
    assert!(
        !raw.contains("review 2026-01"),
        "the source column reached the client"
    );
}

#[test]
fn clean_text_is_clean() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let r = result(&mut server, "check_text", json!({"text": "전장비 전체"}));
    assert_eq!(
        r["structuredContent"],
        json!({"clean": true, "findings": [], "warnings": []})
    );
    assert_eq!(r["content"][0]["text"], "clean: no listed jargon found\n");
}

#[test]
fn crlf_text_numbers_lines_like_the_cli() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let r = result(&mut server, "check_text", json!({"text": "a\r\n플릿\r\n"}));
    assert_eq!(r["structuredContent"]["findings"][0]["where"], 2);
}

#[test]
fn format_changes_the_reading() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let org = result(
        &mut server,
        "check_text",
        json!({"text": "# 플릿", "format": "org"}),
    );
    assert_eq!(org["structuredContent"]["clean"], true);
    let md = result(&mut server, "check_text", json!({"text": "# 플릿"}));
    let findings = md["structuredContent"]["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["where"], 1);
}

#[test]
fn a_missing_default_config_is_a_tool_error() {
    let home = TempDir::new().unwrap();
    let mut server = started(home.path());
    let message = tool_error(&mut server, "check_text", json!({"text": "플릿"}));
    assert!(message.contains("config.toml"), "{message}");
}

#[test]
fn project_dir_adds_project_lists() {
    let home = TempDir::new().unwrap();
    let proj = project(home.path());
    let mut server = started(home.path());
    let r = result(
        &mut server,
        "check_text",
        json!({"text": "사내약어 를 썼다\n", "project_dir": proj.to_str().unwrap()}),
    );
    assert_eq!(
        r["structuredContent"]["findings"],
        json!([{"file": "<text>", "where": 1, "kind": "unexplained", "term": "사내약어", "gloss": ""}])
    );
}

#[test]
fn a_bad_project_dir_is_a_tool_error() {
    let home = TempDir::new().unwrap();
    let proj = project(home.path());
    let file = proj.join("t.csv");
    let missing = home.path().join("nowhere");
    let mut server = started(home.path());
    for dir in [
        "proj".to_string(),
        missing.display().to_string(),
        file.display().to_string(),
    ] {
        let message = tool_error(
            &mut server,
            "check_text",
            json!({"text": "플릿", "project_dir": dir}),
        );
        assert!(message.contains(&dir), "{dir}: {message}");
    }
}

#[test]
fn check_file_walks_up_to_the_project() {
    let home = TempDir::new().unwrap();
    let proj = project(home.path());
    let doc = common::at(&proj, "sub/doc.org");
    fs::write(&doc, "* 현황\n함대 전체\n").unwrap();
    let mut server = started(home.path());
    let path = doc.to_str().unwrap();
    let r = result(&mut server, "check_file", json!({"path": path}));
    assert_eq!(
        r["structuredContent"]["findings"],
        json!([{"file": path, "where": 2, "kind": "replace", "term": "플릿", "gloss": "전장비"}])
    );
}

#[test]
fn check_file_errors() {
    let home = TempDir::new().unwrap();
    let proj = project(home.path());
    let bad_utf8 = proj.join("bad.org");
    fs::write(&bad_utf8, [0xff, 0xfe]).unwrap();
    let bad_json = proj.join("bad.json");
    fs::write(&bad_json, "{").unwrap();
    let missing = proj.join("missing.org");
    let mut server = started(home.path());
    for path in [
        "doc.org".to_string(),
        missing.display().to_string(),
        proj.display().to_string(),
        bad_utf8.display().to_string(),
        bad_json.display().to_string(),
    ] {
        let message = tool_error(&mut server, "check_file", json!({"path": path}));
        assert!(message.contains(&path), "{path}: {message}");
    }
}

#[test]
fn an_invalid_format_is_a_tool_error() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let message = tool_error(
        &mut server,
        "check_text",
        json!({"text": "x", "format": "docx"}),
    );
    assert!(message.contains("docx"), "{message}");
}

#[test]
fn argument_mistakes_are_tool_errors_the_model_can_see() {
    // MCP 2025-11-25 puts input validation errors under tool execution errors.
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    for (tool, arguments, named) in [
        ("check_text", json!({}), "text"),
        ("check_text", json!({"text": 5}), "text"),
        ("check_text", json!({"text": "x", "bogus": 1}), "bogus"),
        (
            "check_file",
            json!({"path": "/x.org", "project_dir": "/"}),
            "project_dir",
        ),
    ] {
        let message = tool_error(&mut server, tool, arguments.clone());
        assert!(message.contains(named), "{arguments}: {message}");
    }
    // Arguments that are not an object break the request itself.
    let reply = call(&mut server, "check_text", json!("not an object"));
    assert_eq!(reply["error"]["code"], -32602);
}

#[test]
fn a_null_optional_argument_counts_as_absent() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let r = result(
        &mut server,
        "check_text",
        json!({"text": "플릿", "format": null, "project_dir": null}),
    );
    assert_eq!(r["structuredContent"]["findings"][0]["term"], "플릿");
}

#[test]
fn list_warnings_reach_structured_content() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    fs::write(
        common::at(home.path(), ".config/silverplate/config.toml"),
        "default_packs = []\n",
    )
    .unwrap();
    let mut server = started(home.path());
    let r = result(&mut server, "check_text", json!({"text": "플릿"}));
    let content = &r["structuredContent"];
    assert_eq!(content["clean"], true);
    let warnings = content["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{content}");
    assert!(warnings[0]
        .as_str()
        .unwrap()
        .contains("default_packs is empty"));
}

#[test]
fn check_file_resolves_dot_dot_before_finding_the_project() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let other = home.path().join("other");
    let plain = home.path().join("plain");
    fs::create_dir_all(&other).unwrap();
    fs::create_dir_all(&plain).unwrap();
    fs::write(
        other.join(".silverplate.toml"),
        "default_packs = false\nterms = [\"t.csv\"]\n",
    )
    .unwrap();
    fs::write(other.join("t.csv"), "term\n전체\n").unwrap();
    fs::write(plain.join("doc.md"), "플릿 전체\n").unwrap();
    let mut server = started(home.path());
    let direct = plain.join("doc.md").display().to_string();
    let dotted = format!("{}/../plain/doc.md", other.display());
    let a = result(&mut server, "check_file", json!({"path": direct}));
    let b = result(&mut server, "check_file", json!({"path": dotted}));
    let terms = |r: &Value| -> Vec<String> {
        r["structuredContent"]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["term"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(terms(&a), ["플릿"]);
    assert_eq!(
        terms(&b),
        terms(&a),
        "the .. path used another project's lists"
    );
}

#[test]
fn check_file_refuses_what_is_not_a_regular_file() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let message = tool_error(&mut server, "check_file", json!({"path": "/dev/null"}));
    assert!(message.contains("/dev/null"), "{message}");
}

#[test]
fn input_over_2_mb_is_a_tool_error() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let big = "a".repeat(2_097_153);
    let file = home.path().join("big.md");
    fs::write(&file, &big).unwrap();
    let mut server = started(home.path());
    let message = tool_error(&mut server, "check_text", json!({"text": big}));
    assert!(message.contains("2 MB"), "{message}");
    let message = tool_error(
        &mut server,
        "check_file",
        json!({"path": file.to_str().unwrap()}),
    );
    assert!(message.contains("2 MB"), "{message}");
    // Exactly at the limit is fine.
    let at_limit = "a".repeat(2_097_152);
    let r = result(&mut server, "check_text", json!({"text": at_limit}));
    assert_eq!(r["structuredContent"]["clean"], true);
}

#[test]
fn a_minimal_environment_still_finds_the_config() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut command = Command::new(BIN);
    // Cleared, so the state folder is `HOME`'s: inside the temporary home.
    command.env_clear().env("HOME", home.path());
    let mut server = Server::spawn(command);
    server.initialize("2025-11-25");
    let r = result(&mut server, "check_text", json!({"text": "플릿"}));
    assert_eq!(r["structuredContent"]["findings"][0]["term"], "플릿");
}

/// `silverplate check --json` in `dir`, parsed.
fn cli_json(dir: &Path, home: &Path, args: &[&str], stdin: Option<&str>) -> Value {
    let mut child = without_packs_vars(&mut Command::new(BIN))
        .arg("check")
        .arg("--json")
        .args(args)
        .current_dir(dir)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    if let Some(text) = stdin {
        input.write_all(text.as_bytes()).unwrap();
    }
    drop(input);
    let out = child.wait_with_output().unwrap();
    serde_json::from_slice(&out.stdout).unwrap()
}

fn without_file(findings: &Value) -> Value {
    let mut findings = findings.clone();
    for f in findings.as_array_mut().unwrap() {
        f.as_object_mut().unwrap().remove("file");
    }
    findings
}

#[test]
fn results_match_silverplate_check_json() {
    let home = TempDir::new().unwrap();
    let proj = project(home.path());
    let docs = [
        (
            "a.org",
            "org",
            "* 현황\n플릿 전체에 사내약어 를 썼다.\n- **강조** 내용\n",
        ),
        (
            "b.md",
            "md",
            "# 플릿 현황\n\n사내약어(설명) 이후 사내약어 다시. 함대 기준\n",
        ),
        (
            "c.html",
            "html",
            "<h1>플릿</h1>\n<p>사내약어 &amp; 함대</p>\n",
        ),
        (
            "d.json",
            "json",
            r#"{"title": "플릿 현황", "summary": "사내약어 적용", "url": "https://example.com/플릿"}"#,
        ),
    ];
    let mut server = started(home.path());
    for (name, format, text) in docs {
        let path = proj.join(name);
        fs::write(&path, text).unwrap();
        let path_str = path.to_str().unwrap();

        let cli = cli_json(&proj, home.path(), &[path_str], None);
        assert!(
            !cli.as_array().unwrap().is_empty(),
            "{name}: no findings to compare"
        );
        let file = result(&mut server, "check_file", json!({"path": path_str}));
        assert_eq!(
            file["structuredContent"]["findings"], cli,
            "{name}: check_file"
        );

        let cli_stdin = cli_json(&proj, home.path(), &["--format", format, "-"], Some(text));
        let text_result = result(
            &mut server,
            "check_text",
            json!({"text": text, "format": format, "project_dir": proj.to_str().unwrap()}),
        );
        assert_eq!(
            without_file(&text_result["structuredContent"]["findings"]),
            without_file(&cli_stdin),
            "{name}: check_text"
        );
    }
}

#[test]
fn check_text_with_a_reader_uses_its_layer() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    demo_reader(
        home.path(),
        "semicon-leader",
        "semicon leader",
        "term,regex,gloss,action\n플릿,,,keep\n",
    );
    let mut server = started(home.path());
    let r = result(&mut server, "check_text", json!({"text": "플릿"}));
    assert_eq!(r["structuredContent"]["clean"], false);
    let r = result(
        &mut server,
        "check_text",
        json!({"text": "플릿", "reader": "semicon-leader"}),
    );
    assert_eq!(r["structuredContent"]["clean"], true, "{r}");
}

#[test]
fn an_unknown_reader_is_a_tool_error() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let message = tool_error(
        &mut server,
        "check_text",
        json!({"text": "플릿", "reader": "ceo"}),
    );
    assert!(message.contains("unknown reader `ceo`"), "{message}");
}

#[test]
fn a_null_reader_means_no_reader() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let plain = result(&mut server, "check_text", json!({"text": "플릿 커밋"}));
    let null = result(
        &mut server,
        "check_text",
        json!({"text": "플릿 커밋", "reader": null}),
    );
    assert_eq!(plain["structuredContent"], null["structuredContent"]);
    assert_eq!(plain["structuredContent"]["clean"], false);
}

#[test]
fn list_readers_lists_ids_and_names() {
    let home = TempDir::new().unwrap();
    demo_reader(home.path(), "semicon-leader", "semicon leader", "term\n");
    demo_reader(home.path(), "it-reader", "it-reader", "term\n");
    let mut server = started(home.path());
    let r = result(&mut server, "list_readers", json!({}));
    assert_eq!(
        r["structuredContent"],
        json!({"readers": [
            {"id": "it-reader", "name": "it-reader", "audience": "management"},
            {"id": "semicon-leader", "name": "semicon leader", "audience": "management"},
        ]})
    );
    assert_eq!(
        r["content"][0]["text"],
        "it-reader \u{2014} it-reader\nsemicon-leader \u{2014} semicon leader"
    );
    let message = tool_error(&mut server, "list_readers", json!({"x": "y"}));
    assert!(message.contains("unknown argument"), "{message}");
    let r = result(&mut server, "list_readers", json!({}));
    assert!(r.get("isError").is_none());
}

#[test]
fn list_readers_marks_engineer_readers() {
    let home = TempDir::new().unwrap();
    engineer_reader(
        home.path(),
        "process-engineer",
        "공정·설비 엔지니어",
        "term\n",
    );
    let mut server = started(home.path());
    let r = result(&mut server, "list_readers", json!({}));
    assert_eq!(
        r["structuredContent"]["readers"][0],
        json!({"id": "process-engineer", "name": "공정·설비 엔지니어", "audience": "engineer"})
    );
    assert_eq!(
        r["content"][0]["text"],
        "process-engineer \u{2014} 공정·설비 엔지니어 (engineer)"
    );
}

#[test]
fn list_readers_with_none_configured() {
    let home = TempDir::new().unwrap();
    let mut server = started(home.path());
    let r = result(&mut server, "list_readers", json!({}));
    assert_eq!(r["structuredContent"], json!({"readers": []}));
    assert_eq!(r["content"][0]["text"], "no readers configured");
}

#[test]
fn a_reader_gives_the_same_findings_as_the_cli() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    demo_reader(
        home.path(),
        "it-reader",
        "IT reader",
        "term,regex,gloss,action\nKPI,,핵심 지표,replace\n플릿,,,keep\n",
    );
    let text = "플릿 KPI 커밋";
    let cli = cli_json(
        home.path(),
        home.path(),
        &["--reader", "it-reader", "-"],
        Some(text),
    );
    assert!(!cli.as_array().unwrap().is_empty());
    let mut server = started(home.path());
    let r = result(
        &mut server,
        "check_text",
        json!({"text": text, "reader": "it-reader"}),
    );
    let findings = r["structuredContent"]["findings"].clone();
    for f in findings.as_array().unwrap() {
        assert_eq!(f["file"], "<text>");
    }
    let mut mcp = findings;
    for f in mcp.as_array_mut().unwrap() {
        f["file"] = json!("<stdin>");
    }
    assert_eq!(mcp, cli);
}

// ---- the golden apple prompt ---------------------------------------------------

fn get_prompt(server: &mut Server, arguments: Value) -> Value {
    server.request(
        7,
        "prompts/get",
        json!({"name": "golden_apple", "arguments": arguments}),
    )
}

#[test]
fn initialize_advertises_prompts() {
    let home = TempDir::new().unwrap();
    let mut server = Server::start(home.path());
    let init = server.initialize("2025-11-25");
    assert!(init["result"]["capabilities"]["prompts"].is_object());
    let text = init["result"]["instructions"].as_str().unwrap();
    assert!(text.contains("golden_apple"));
}

#[test]
fn prompts_list_has_the_golden_apple() {
    let home = TempDir::new().unwrap();
    let mut server = started(home.path());
    let reply = server.request(2, "prompts/list", json!({}));
    let prompts = reply["result"]["prompts"].as_array().unwrap();
    assert_eq!(prompts.len(), 1, "{reply}");
    assert_eq!(prompts[0]["name"], "golden_apple");
    let args = prompts[0]["arguments"].as_array().unwrap();
    assert_eq!(args.len(), 4);
    for (arg, name) in args.iter().zip(["reader", "packs", "language", "project_dir"]) {
        assert_eq!(arg["name"], name);
        assert_eq!(arg["required"], false);
    }
}

// ---- packs chosen by name ------------------------------------------------------

/// `demo_config` plus the pack `id` under `named_packs`, with one guide file.
fn named_pack(home: &Path, id: &str, display_name: &str, guide: &str) {
    let dir = common::at(home, ".config/silverplate");
    fs::write(
        dir.join("config.toml"),
        format!("default_packs = [\"packs/demo\"]\nnamed_packs = [\"packs/{id}\"]\n"),
    )
    .unwrap();
    let pack = dir.join("packs").join(id);
    fs::create_dir_all(&pack).unwrap();
    fs::write(
        pack.join("pack.toml"),
        format!(
            "name = \"{id}\"\ndisplay_name = \"{display_name}\"\nlists = []\nguide = \"guide.md\"\n"
        ),
    )
    .unwrap();
    fs::write(pack.join("guide.md"), guide).unwrap();
}

fn with_story(home: &Path) {
    demo_config(home);
    named_pack(home, "story", "Story guide", "S");
    engineer_reader(
        home,
        "process-engineer",
        "공정·설비 엔지니어",
        "term,regex,gloss,action\nBH-FDR,,,keep\n",
    );
}

const STORY_HEADING: &str = "## Guide for this document: Story guide (`story`)";

#[test]
fn writing_guide_and_the_prompt_take_packs() {
    let home = TempDir::new().unwrap();
    with_story(home.path());
    let mut server = started(home.path());
    for arguments in [
        json!({"packs": "story"}),
        json!({"reader": "process-engineer", "packs": "story"}),
    ] {
        let r = result(&mut server, "writing_guide", arguments.clone());
        assert!(r.get("isError").is_none(), "{r}");
        let text = r["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(STORY_HEADING), "{text}");
        assert_eq!(r["structuredContent"]["warnings"], json!([]));
        let prompt = get_prompt(&mut server, arguments);
        assert_eq!(prompt["result"]["messages"][0]["content"]["text"], text);
    }
}

#[test]
fn writing_guide_takes_language_and_project_dir() {
    let home = TempDir::new().unwrap();
    with_story(home.path());
    let mut server = started(home.path());
    let message = tool_error(&mut server, "writing_guide", json!({"language": "fr"}));
    assert!(message.contains("language must be ko or en"), "{message}");
    let reply = get_prompt(&mut server, json!({"language": "fr"}));
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
    assert!(reply["error"]["message"]
        .as_str()
        .unwrap()
        .contains("language must be ko or en"));
    let r = result(&mut server, "writing_guide", json!({"language": "en"}));
    assert!(r.get("isError").is_none(), "{r}");

    let proj = home.path().join("folder");
    fs::create_dir_all(&proj).unwrap();
    fs::write(proj.join(".silverplate.toml"), "chosen_packs = [\"story\"]\n").unwrap();
    let dir = proj.to_str().unwrap();
    let r = result(&mut server, "writing_guide", json!({"project_dir": dir}));
    assert!(r.get("isError").is_none(), "{r}");
    let text = r["content"][0]["text"].as_str().unwrap();
    assert!(text.contains(STORY_HEADING), "{text}");
    let prompt = get_prompt(&mut server, json!({"project_dir": dir}));
    assert_eq!(prompt["result"]["messages"][0]["content"]["text"], text);
    let message = tool_error(&mut server, "writing_guide", json!({"project_dir": "rel"}));
    assert!(message.contains("project_dir must be an absolute path"), "{message}");
}

#[test]
fn packs_of_only_commas_mean_none() {
    let home = TempDir::new().unwrap();
    with_story(home.path());
    let mut server = started(home.path());
    let none = result(&mut server, "writing_guide", json!({}));
    let commas = result(&mut server, "writing_guide", json!({"packs": " , "}));
    assert_eq!(commas, none);
    assert!(none["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Guides for one kind of document: story (Story guide)."));
}

#[test]
fn a_repeated_pack_appears_once() {
    let home = TempDir::new().unwrap();
    with_story(home.path());
    let mut server = started(home.path());
    let r = result(
        &mut server,
        "writing_guide",
        json!({"packs": "story, story"}),
    );
    let text = r["content"][0]["text"].as_str().unwrap();
    assert_eq!(text.matches(STORY_HEADING).count(), 1, "{text}");
}

#[test]
fn guide_cli_equals_writing_guide() {
    let home = TempDir::new().unwrap();
    with_story(home.path());
    let mut server = started(home.path());
    for (args, arguments) in [
        (vec![], json!({})),
        (
            vec!["--reader", "process-engineer"],
            json!({"reader": "process-engineer"}),
        ),
        (
            vec!["--reader", "process-engineer", "--pack", "story"],
            json!({"reader": "process-engineer", "packs": "story"}),
        ),
    ] {
        let r = result(&mut server, "writing_guide", arguments);
        let text = r["content"][0]["text"].as_str().unwrap();
        let mut c = Command::new(BIN);
        without_packs_vars(&mut c)
            .arg("guide")
            .args(&args)
            .current_dir(home.path())
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path().join(".config"))
            .env("XDG_STATE_HOME", home.path().join("state"));
        let o = c.output().unwrap();
        assert_eq!(
            o.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
        // The text already ends in a newline, so the command prints it as it is.
        assert_eq!(String::from_utf8(o.stdout).unwrap(), text, "{args:?}");
    }
}

#[test]
fn an_unknown_pack_is_a_tool_error_and_invalid_params() {
    let home = TempDir::new().unwrap();
    with_story(home.path());
    let mut server = started(home.path());
    let message = tool_error(&mut server, "writing_guide", json!({"packs": "Story"}));
    assert!(
        message.starts_with("unknown pack `Story`; packs chosen by name: story"),
        "{message}"
    );
    let reply = get_prompt(&mut server, json!({"packs": "Story"}));
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
    assert!(reply["error"]["message"]
        .as_str()
        .unwrap()
        .starts_with("unknown pack `Story`"));
    let message = tool_error(
        &mut server,
        "writing_guide",
        json!({"reader": "ceo", "packs": "Story"}),
    );
    assert!(message.starts_with("unknown reader `ceo`"), "{message}");
}

#[test]
fn prompts_get_gives_one_user_message_with_the_reader_words() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    demo_reader(
        home.path(),
        "semicon-leader",
        "semicon leader",
        "term,regex,gloss,action\n플릿,,,keep\n",
    );
    let mut server = started(home.path());
    let reply = get_prompt(&mut server, json!({"reader": "semicon-leader"}));
    let messages = reply["result"]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{reply}");
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"]["type"], "text");
    let text = messages[0]["content"]["text"].as_str().unwrap();
    assert!(text.contains("- 플릿: keep as written"), "{text}");
    assert!(!text.contains("- 플릿 → 전장비"), "{text}");
    assert!(
        text.contains("with document set to the draft's file name or title and reader \"semicon-leader\""),
        "{text}"
    );
    // Without a reader the default list speaks, and a null argument is absent.
    let reply = get_prompt(&mut server, json!({"reader": null}));
    let text = reply["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(text.contains("- 플릿 → 전장비"), "{text}");
    assert!(text.contains("semicon-leader (semicon leader)"), "{text}");
}

#[test]
fn prompts_get_carries_list_warnings_and_says_when_no_words_are_configured() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    fs::write(
        common::at(home.path(), ".config/silverplate/config.toml"),
        "default_packs = []\n",
    )
    .unwrap();
    let mut server = started(home.path());
    let reply = get_prompt(&mut server, json!({}));
    let text = reply["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(text.contains("## Warnings\n- "), "{text}");
    assert!(text.contains("default_packs is empty"), "{text}");
    assert!(text.contains("No words are configured"), "{text}");
}

#[test]
fn prompts_get_errors_are_protocol_errors() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let reply = get_prompt(&mut server, json!({"reader": "ceo"}));
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
    assert!(reply["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unknown reader"));
    let reply = get_prompt(&mut server, json!({"other": "x"}));
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
    let reply = get_prompt(&mut server, json!({"reader": 3}));
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
    let reply = server.request(8, "prompts/get", json!({"name": "nope"}));
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
}

#[test]
fn prompts_get_without_a_config_is_an_internal_error() {
    let home = TempDir::new().unwrap();
    let mut server = started(home.path());
    let reply = get_prompt(&mut server, json!({}));
    assert_eq!(reply["error"]["code"], -32603, "{reply}");
}

#[test]
fn prompts_get_follows_the_reader_audience() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let dir = common::at(home.path(), ".config/silverplate");
    fs::write(
        common::at(&dir, "packs/demo/pack.toml"),
        "name = \"demo\"\nlists = [\"terms.csv\"]\nguide = \"all.md\"\n\
management_guide = \"mgmt.md\"\nengineer_guide = \"eng.md\"\n",
    )
    .unwrap();
    for (file, text) in [
        ("all.md", "ALL-GUIDE"),
        ("mgmt.md", "MGMT-GUIDE"),
        ("eng.md", "ENG-GUIDE"),
    ] {
        fs::write(common::at(&dir, "packs/demo").join(file), text).unwrap();
    }
    fs::write(
        common::at(&dir, "packs/demo/terms.csv"),
        "term,regex,gloss,action,audience\n플릿,,전장비,replace,\nKPI,,핵심 지표,replace,management\n",
    )
    .unwrap();
    let reader = common::at(&dir, "readers/process-engineer");
    fs::create_dir_all(&reader).unwrap();
    fs::write(
        reader.join("pack.toml"),
        "name = \"process-engineer\"\naudience = \"engineer\"\nlists = []\nguide = \"guide.md\"\n",
    )
    .unwrap();
    fs::write(reader.join("guide.md"), "READER-GUIDE").unwrap();
    let mut server = started(home.path());
    let reply = get_prompt(&mut server, json!({"reader": "process-engineer"}));
    let text = reply["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    let all = text.find("ALL-GUIDE").unwrap_or_else(|| panic!("{text}"));
    let eng = text.find("ENG-GUIDE").unwrap_or_else(|| panic!("{text}"));
    let own = text
        .find("READER-GUIDE")
        .unwrap_or_else(|| panic!("{text}"));
    assert!(all < eng && eng < own, "{text}");
    assert!(text.contains("- 플릿 → 전장비"), "{text}");
    assert!(!text.contains("MGMT-GUIDE"), "{text}");
    assert!(!text.contains("- KPI"), "{text}");
    assert_eq!(
        reply["result"]["description"],
        "Write for an engineer reader with the golden apple words"
    );
    let reply = get_prompt(&mut server, json!({}));
    let text = reply["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    let all = text.find("ALL-GUIDE").unwrap_or_else(|| panic!("{text}"));
    let mgmt = text.find("MGMT-GUIDE").unwrap_or_else(|| panic!("{text}"));
    assert!(all < mgmt, "{text}");
    assert!(text.contains("- KPI → 핵심 지표"), "{text}");
    assert!(!text.contains("ENG-GUIDE"), "{text}");
    assert_eq!(
        reply["result"]["description"],
        "Write for management with the golden apple words"
    );
}

#[test]
fn writing_guide_gives_the_prompt_text() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    engineer_reader(
        home.path(),
        "process-engineer",
        "공정·설비 엔지니어",
        "term,regex,gloss,action\nBH-FDR,,,keep\n",
    );
    let mut server = started(home.path());
    for arguments in [json!({}), json!({"reader": "process-engineer"})] {
        let r = result(&mut server, "writing_guide", arguments.clone());
        assert!(r.get("isError").is_none(), "{r}");
        let text = r["content"][0]["text"].as_str().unwrap();
        assert_eq!(r["structuredContent"]["guide"], text);
        assert_eq!(r["structuredContent"]["warnings"], json!([]));
        let prompt = get_prompt(&mut server, arguments);
        assert_eq!(prompt["result"]["messages"][0]["content"]["text"], text);
    }
}

#[test]
fn writing_guide_carries_the_reader_history() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    demo_reader(
        home.path(),
        "technology-leader",
        "technology leader",
        "term,regex,gloss,action\nKPI,,,keep\n",
    );
    let dir = home
        .path()
        .join(".config/silverplate/readers/technology-leader");
    fs::write(
        dir.join("pack.toml"),
        "name = \"technology-leader\"\ndisplay_name = \"technology leader\"\nlists = [\"terms.csv\"]\nhistory = \"history.md\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("history.md"),
        "- 2026-11-11 · 요약을 결정 요청으로 고침\n",
    )
    .unwrap();
    let mut server = started(home.path());
    let r = result(
        &mut server,
        "writing_guide",
        json!({"reader": "technology-leader"}),
    );
    assert!(r.get("isError").is_none(), "{r}");
    let text = r["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("## Correction history"), "{text}");
    assert!(
        text.contains("- 2026-11-11 · 요약을 결정 요청으로 고침"),
        "{text}"
    );
    assert_eq!(r["structuredContent"]["warnings"], json!([]));
    let prompt = get_prompt(&mut server, json!({"reader": "technology-leader"}));
    assert_eq!(prompt["result"]["messages"][0]["content"]["text"], text);
    let none = result(&mut server, "writing_guide", json!({}));
    let none_text = none["content"][0]["text"].as_str().unwrap();
    assert!(!none_text.contains("## Correction history"), "{none_text}");
}

#[test]
fn writing_guide_errors_are_tool_errors() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let message = tool_error(&mut server, "writing_guide", json!({"reader": "ceo"}));
    assert!(message.contains("unknown reader `ceo`"), "{message}");
    let message = tool_error(&mut server, "writing_guide", json!({"x": "y"}));
    assert!(message.contains("unknown argument"), "{message}");
    let message = tool_error(&mut server, "writing_guide", json!({"reader": 3}));
    assert!(message.contains("reader must be a string"), "{message}");
    let message = tool_error(&mut server, "writing_guide", json!({"packs": 3}));
    assert!(message.contains("packs must be a string"), "{message}");

    let empty = TempDir::new().unwrap();
    let mut server = started(empty.path());
    tool_error(&mut server, "writing_guide", json!({}));
}

#[test]
fn an_engineer_reader_gives_the_same_findings_as_the_cli() {
    let home = TempDir::new().unwrap();
    let dir = common::at(home.path(), ".config/silverplate");
    fs::create_dir_all(common::at(&dir, "packs/demo")).unwrap();
    fs::write(
        dir.join("config.toml"),
        "default_packs = [\"packs/demo\"]\n",
    )
    .unwrap();
    fs::write(
        common::at(&dir, "packs/demo/pack.toml"),
        "name = \"demo\"\nlists = [\"terms.csv\"]\n",
    )
    .unwrap();
    fs::write(
        common::at(&dir, "packs/demo/terms.csv"),
        "term,regex,gloss,action,audience\n플릿,,전장비,replace,\nKPI,,핵심 지표,replace,management\n",
    )
    .unwrap();
    engineer_reader(
        home.path(),
        "process-engineer",
        "공정·설비 엔지니어",
        "term,regex,gloss,action\n커밋,,,keep\n",
    );
    let text = "플릿 KPI 커밋";
    let cli = cli_json(
        home.path(),
        home.path(),
        &["--reader", "process-engineer", "-"],
        Some(text),
    );
    assert!(!cli.as_array().unwrap().is_empty());
    assert!(!cli.to_string().contains("KPI"), "{cli}");
    let mut server = started(home.path());
    let r = result(
        &mut server,
        "check_text",
        json!({"text": text, "reader": "process-engineer"}),
    );
    let mut mcp = r["structuredContent"]["findings"].clone();
    for f in mcp.as_array_mut().unwrap() {
        assert_eq!(f["file"], "<text>");
        f["file"] = json!("<stdin>");
    }
    assert_eq!(mcp, cli);
    assert!(!mcp.to_string().contains("KPI"), "{mcp}");
}

/// The lists read from a fake GitLab packs project.
mod remote {
    use super::*;
    use crate::common::fake_gitlab::{closed_port_url, FakeGitlab};
    use crate::common::{format_date, now_epoch};

    const TOKEN: &str = "tok-SECRET-0123456789";
    const WRONG_TOKEN: &str = "tok-WRONG-9876543210";
    const HEAD1: &str = "1111111111111111111111111111111111111111";
    const HEAD2: &str = "2222222222222222222222222222222222222222";
    const PACK_TOML: &str = "name = \"demo\"\nlists = [\"terms.csv\"]\n";

    fn terms(gloss: &str) -> String {
        format!("term,regex,gloss,action\n플릿,,{gloss},replace\n")
    }

    /// A packs project at `HEAD1` with one pack: 플릿 → 전장비.
    fn packs_repo() -> FakeGitlab {
        let fake = FakeGitlab::start("acme/lists");
        fake.require_token(TOKEN);
        fake.put_file("config.toml", b"default_packs = [\"packs/demo\"]\n");
        fake.put_file("packs/demo/pack.toml", PACK_TOML.as_bytes());
        fake.put_file("packs/demo/terms.csv", terms("전장비").as_bytes());
        fake.set_head(HEAD1);
        fake
    }

    fn add_cio(fake: &FakeGitlab) {
        fake.put_file(
            "readers/it-reader/pack.toml",
            b"name = \"it-reader\"\ndisplay_name = \"IT reader\"\nlists = [\"t.csv\"]\n",
        );
        fake.put_file(
            "readers/it-reader/t.csv",
            "term,regex,gloss,action\n커밋,,기록,replace\n".as_bytes(),
        );
    }

    /// A server in remote mode on an empty home, with its copies in `cache`.
    fn start(url: &str, cache: &Path, token: &str) -> (Server, TempDir) {
        let home = TempDir::new().unwrap();
        let mut command = Command::new(BIN);
        without_packs_vars(&mut command)
            .env("XDG_CONFIG_HOME", home.path().join(".config"))
            .env("XDG_STATE_HOME", home.path().join("state"))
            .env("HOME", home.path())
            .env("SILVERPLATE_PACKS_URL", url)
            .env("SILVERPLATE_PACKS_TOKEN", token)
            .env("SILVERPLATE_CACHE_DIR", cache);
        let mut server = Server::spawn(command);
        server.initialize("2025-11-25");
        (server, home)
    }

    /// No reply may carry a token.
    fn clean(reply: Value) -> Value {
        let text = reply.to_string();
        for secret in [TOKEN, WRONG_TOKEN] {
            assert!(!text.contains(secret), "token in a reply: {text}");
        }
        reply
    }

    fn rresult(server: &mut Server, tool: &str, arguments: Value) -> Value {
        let reply = clean(call(server, tool, arguments));
        assert!(reply.get("error").is_none(), "protocol error: {reply}");
        reply["result"].clone()
    }

    fn rprompt(server: &mut Server, arguments: Value) -> Value {
        clean(get_prompt(server, arguments))
    }

    fn warnings(r: &Value) -> Vec<String> {
        r["structuredContent"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w.as_str().unwrap().to_string())
            .collect()
    }

    /// The old-copy warning a copy made between `before` and `after` can carry.
    fn old_lines(before: u64, after: u64) -> Vec<String> {
        let mut d = vec![format_date(before), format_date(after)];
        d.dedup();
        d.iter()
            .map(|d| format!("word lists from {d} (GitLab not reachable)"))
            .collect()
    }

    fn found(r: &Value) -> usize {
        r["structuredContent"]["findings"].as_array().unwrap().len()
    }

    #[test]
    fn check_text_uses_the_newest_commit_on_each_call() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&fake.url(), cache.path(), TOKEN);
        let r = rresult(&mut server, "check_text", json!({"text": "플릿"}));
        assert_eq!(r["structuredContent"]["findings"][0]["gloss"], "전장비");
        fake.put_file("packs/demo/terms.csv", terms("모든 장비").as_bytes());
        fake.set_head(HEAD2);
        let r = rresult(&mut server, "check_text", json!({"text": "플릿"}));
        assert_eq!(r["structuredContent"]["findings"][0]["gloss"], "모든 장비");
        assert!(warnings(&r).is_empty(), "{r}");
    }

    #[test]
    fn unreachable_with_a_copy_gives_findings_and_a_dated_warning() {
        let fake = packs_repo();
        let url = fake.url();
        let cache = TempDir::new().unwrap();
        let before = now_epoch();
        let (mut server, _home) = start(&url, cache.path(), TOKEN);
        rresult(&mut server, "check_text", json!({"text": "플릿"}));
        fake.stop();
        let r = rresult(&mut server, "check_text", json!({"text": "플릿"}));
        let lines = old_lines(before, now_epoch());
        let w = warnings(&r);
        assert!(w.len() == 1 && lines.contains(&w[0]), "{r}");
        assert_eq!(r["structuredContent"]["clean"], false);
        assert_eq!(found(&r), 1);
        let text = r["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(&format!("warning: {}\n", w[0])), "{text}");
    }

    #[test]
    fn unreachable_without_a_copy_is_a_tool_error() {
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&closed_port_url(), cache.path(), TOKEN);
        let r = rresult(&mut server, "check_text", json!({"text": "플릿"}));
        assert_eq!(r["isError"], true, "{r}");
        assert!(r.get("structuredContent").is_none(), "{r}");
        let text = r["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("GitLab"), "{text}");
    }

    #[test]
    fn a_refused_token_is_a_tool_error_and_never_shows_the_token() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&fake.url(), cache.path(), WRONG_TOKEN);
        for (tool, args) in [
            ("check_text", json!({"text": "플릿"})),
            ("list_readers", json!({})),
            ("writing_guide", json!({})),
        ] {
            let r = rresult(&mut server, tool, args);
            assert_eq!(r["isError"], true, "{tool}: {r}");
            assert!(r.get("structuredContent").is_none(), "{tool}: {r}");
        }
        let reply = rprompt(&mut server, json!({}));
        assert_eq!(reply["error"]["code"], -32603, "{reply}");
        assert!(reply.get("result").is_none(), "{reply}");
    }

    #[test]
    fn list_readers_and_the_prompt_read_the_same_copy_as_the_checks() {
        let fake = packs_repo();
        add_cio(&fake);
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&fake.url(), cache.path(), TOKEN);
        let r = rresult(&mut server, "list_readers", json!({}));
        let ids: Vec<&str> = r["structuredContent"]["readers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["it-reader"], "{r}");
        let reply = rprompt(&mut server, json!({}));
        let text = reply["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(text.contains("it-reader (IT reader)"), "{text}");
        let r = rresult(&mut server, "writing_guide", json!({}));
        let guide = r["structuredContent"]["guide"].as_str().unwrap();
        assert!(guide.contains("it-reader (IT reader)"), "{r}");
        let r = rresult(
            &mut server,
            "check_text",
            json!({"text": "커밋", "reader": "it-reader"}),
        );
        assert_eq!(found(&r), 1, "{r}");
    }

    #[test]
    fn the_prompt_says_the_lists_are_old_when_they_are() {
        let fake = packs_repo();
        let url = fake.url();
        let cache = TempDir::new().unwrap();
        let before = now_epoch();
        let (mut server, _home) = start(&url, cache.path(), TOKEN);
        rresult(&mut server, "check_text", json!({"text": "플릿"}));
        fake.stop();
        let reply = rprompt(&mut server, json!({}));
        let text = reply["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        let at = old_lines(before, now_epoch())
            .iter()
            .find_map(|l| text.find(&format!("- {l}\n")))
            .unwrap_or_else(|| panic!("{text}"));
        assert!(text.find("## Warnings").unwrap() < at, "{text}");
        assert!(at < text.find("## Words").unwrap(), "{text}");
    }

    #[test]
    fn a_call_makes_one_head_request_and_no_more_when_main_has_not_moved() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&fake.url(), cache.path(), TOKEN);
        rresult(&mut server, "check_text", json!({"text": "플릿"}));
        let first = fake.requests().len();
        rresult(&mut server, "check_text", json!({"text": "플릿"}));
        assert_eq!(fake.requests().len(), first + 1, "{:?}", fake.requests());
    }

    /// `silverplate check --reader … --json -` on the packs copy in `cache`.
    fn cli_findings(cache: &Path, url: &str, reader: Option<&str>, text: &str) -> Value {
        let home = TempDir::new().unwrap();
        let mut command = Command::new(BIN);
        without_packs_vars(&mut command)
            .arg("check")
            .arg("--json")
            .args(reader.map(|r| ["--reader", r]).into_iter().flatten())
            .arg("-")
            .env("XDG_CONFIG_HOME", home.path().join(".config"))
            .env("XDG_STATE_HOME", home.path().join("state"))
            .env("HOME", home.path())
            .env("SILVERPLATE_PACKS_URL", url)
            .env("SILVERPLATE_PACKS_TOKEN", TOKEN)
            .env("SILVERPLATE_CACHE_DIR", cache)
            .current_dir(home.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(text.as_bytes()).unwrap();
        drop(input);
        let o = child.wait_with_output().unwrap();
        for stream in [&o.stdout, &o.stderr] {
            assert!(!String::from_utf8_lossy(stream).contains(TOKEN));
        }
        serde_json::from_slice(&o.stdout).unwrap()
    }

    #[test]
    fn the_mcp_findings_equal_the_cli_findings_from_the_same_copy() {
        let fake = packs_repo();
        add_cio(&fake);
        let url = fake.url();
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&url, cache.path(), TOKEN);
        rresult(&mut server, "check_text", json!({"text": "플릿"}));
        fake.stop();
        let text = "플릿과 커밋을 확인\n";
        for reader in [None, Some("it-reader")] {
            let args = match reader {
                None => json!({"text": text}),
                Some(r) => json!({"text": text, "reader": r}),
            };
            let r = rresult(&mut server, "check_text", args);
            let cli = cli_findings(cache.path(), &url, reader, text);
            assert!(!cli.as_array().unwrap().is_empty(), "{cli}");
            assert_eq!(
                without_file(&r["structuredContent"]["findings"]),
                without_file(&cli),
                "reader {reader:?}"
            );
        }
    }

    /// Every file under `dir` with its bytes, by relative path.
    fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
            for e in fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(root, &p, out);
                } else {
                    let rel = p.strip_prefix(root).unwrap().display().to_string();
                    out.push((rel, fs::read(&p).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, dir, &mut out);
        out.sort();
        out
    }

    fn suggest_args() -> Value {
        json!({"word": "플릿", "kind": "replace", "plain": "전장비",
               "sentence": "플릿 전체를 점검했다", "suggested_by": "colleague"})
    }

    /// One `key: value` line of an issue body (empty when the value is empty).
    fn field(description: &str, key: &str) -> String {
        description
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{key}:")))
            .unwrap_or_else(|| panic!("no {key} in {description}"))
            .trim()
            .to_string()
    }

    fn no_token_on_stderr(server: &Server) {
        let err = server.stderr_text();
        for secret in [TOKEN, WRONG_TOKEN] {
            assert!(!err.contains(secret), "token on stderr: {err}");
        }
    }

    /// The text of a tool error; also checks the token is not on the server's stderr.
    fn serr(server: &mut Server, args: Value) -> String {
        let r = rresult(server, "suggest_term", args);
        assert_eq!(r["isError"], true, "{r}");
        assert!(r.get("structuredContent").is_none(), "{r}");
        no_token_on_stderr(server);
        r["content"][0]["text"].as_str().unwrap().to_string()
    }

    #[test]
    fn suggest_term_creates_one_issue_with_the_fixed_body() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&fake.url(), cache.path(), TOKEN);
        let r = rresult(&mut server, "suggest_term", suggest_args());
        assert!(r.get("isError").is_none(), "{r}");
        assert_eq!(r["structuredContent"]["issue"], 1, "{r}");
        assert_eq!(r["structuredContent"]["active"], false);
        let url = r["structuredContent"]["url"].as_str().unwrap();
        assert_eq!(
            r["content"][0]["text"],
            format!(
                "Suggestion sent as issue #1: {url}. The word is not active until a maintainer of the packs repo accepts it."
            )
        );
        let issues = fake.issues();
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0]["labels"], "suggestion");
        assert!(issues[0]["title"]
            .as_str()
            .unwrap()
            .starts_with("suggestion: "));
        let d = issues[0]["description"].as_str().unwrap();
        assert_eq!(field(d, "word"), "플릿");
        assert_eq!(field(d, "kind"), "replace");
        assert_eq!(field(d, "plain"), "전장비");
        assert_eq!(field(d, "sentence"), "플릿 전체를 점검했다");
        assert_eq!(field(d, "suggested-by"), "colleague");
        assert_eq!(field(d, "reader"), "");
        no_token_on_stderr(&server);
    }

    #[test]
    fn suggest_term_never_changes_what_the_check_finds() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&fake.url(), cache.path(), TOKEN);
        let before = rresult(&mut server, "check_text", json!({"text": "플릿"}));
        let files = tree(&cache.path().join("snapshots-v2"));
        assert!(!files.is_empty());
        let args = json!({"word": "플릿", "kind": "keep", "sentence": "플릿은 그대로 둔다"});
        rresult(&mut server, "suggest_term", args);
        let after = rresult(&mut server, "check_text", json!({"text": "플릿"}));
        assert_eq!(before["structuredContent"], after["structuredContent"]);
        assert_eq!(files, tree(&cache.path().join("snapshots-v2")));
        assert_eq!(fake.issues().len(), 1);
    }

    #[test]
    fn an_unreachable_gitlab_is_a_not_sent_error() {
        let fake = packs_repo();
        let url = fake.url();
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&url, cache.path(), TOKEN);
        rresult(&mut server, "check_text", json!({"text": "플릿"}));
        fake.stop();
        let text = serr(&mut server, suggest_args());
        assert_eq!(
            text,
            "Not sent: GitLab is not reachable. Nothing was saved; send it again when GitLab can be reached."
        );
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&closed_port_url(), cache.path(), TOKEN);
        assert!(serr(&mut server, suggest_args()).starts_with("Not sent"));
    }

    #[test]
    fn a_refused_token_is_a_not_sent_error_without_the_token() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&fake.url(), cache.path(), WRONG_TOKEN);
        let text = serr(&mut server, suggest_args());
        assert_eq!(text, "Not sent: GitLab refused the packs token.");
        assert!(fake.issues().is_empty());
    }

    #[test]
    fn copy_only_mode_never_contacts_gitlab() {
        let cache = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();
        let mut command = Command::new(BIN);
        without_packs_vars(&mut command)
            .env("XDG_CONFIG_HOME", home.path().join(".config"))
            .env("XDG_STATE_HOME", home.path().join("state"))
            .env("HOME", home.path())
            .env("SILVERPLATE_PACKS_OFFLINE", "1")
            .env("SILVERPLATE_CACHE_DIR", cache.path());
        let mut server = Server::spawn(command);
        server.initialize("2025-11-25");
        let text = serr(&mut server, suggest_args());
        assert_eq!(
            text,
            "Not sent: this PC does not use GitLab (copy-only mode). Nothing was saved; send it again from a PC that uses the packs repo."
        );
    }

    #[test]
    fn the_sentence_is_required() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&fake.url(), cache.path(), TOKEN);
        let text = serr(&mut server, json!({"word": "플릿", "kind": "keep"}));
        assert!(text.contains("sentence"), "{text}");
        let args = json!({"word": "플릿", "kind": "keep", "sentence": "  "});
        let text = serr(&mut server, args);
        assert!(text.contains("sentence"), "{text}");
        assert!(fake.issues().is_empty());
    }

    #[test]
    fn an_unknown_kind_is_an_error() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&fake.url(), cache.path(), TOKEN);
        let args = json!({"word": "플릿", "kind": "delete", "sentence": "문장"});
        let text = serr(&mut server, args);
        assert!(text.contains("kind"), "{text}");
        let args = json!({"word": "플릿", "kind": "replace", "sentence": "문장"});
        let text = serr(&mut server, args);
        assert!(text.contains("plain"), "{text}");
        assert!(fake.issues().is_empty());
    }

    #[test]
    fn an_unknown_reader_is_an_error_naming_the_known_ones() {
        let fake = packs_repo();
        add_cio(&fake);
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&fake.url(), cache.path(), TOKEN);
        let mut args = suggest_args();
        args["reader"] = json!("ceo");
        let text = serr(&mut server, args);
        assert!(text.contains("unknown reader `ceo`"), "{text}");
        assert!(text.contains("it-reader"), "{text}");
        assert!(fake.issues().is_empty());
        let mut args = suggest_args();
        args["reader"] = json!("it-reader");
        let r = rresult(&mut server, "suggest_term", args);
        assert!(r.get("isError").is_none(), "{r}");
        assert_eq!(fake.issues().len(), 1);
    }

    #[test]
    fn the_layer_is_a_default_pack_of_the_copy_or_reader() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&fake.url(), cache.path(), TOKEN);
        let mut args = suggest_args();
        args["layer"] = json!("someone-else");
        let text = serr(&mut server, args);
        assert_eq!(
            text,
            "unknown layer `someone-else`; known layers: demo, reader"
        );
        assert!(fake.issues().is_empty());
        for layer in ["demo", "reader"] {
            let mut args = suggest_args();
            args["layer"] = json!(layer);
            let r = rresult(&mut server, "suggest_term", args);
            assert!(r.get("isError").is_none(), "{r}");
        }
        let issues = fake.issues();
        assert_eq!(issues.len(), 2);
        let d = issues[0]["description"].as_str().unwrap();
        assert_eq!(field(d, "layer"), "demo");
    }

    #[test]
    fn a_null_optional_means_absent() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&fake.url(), cache.path(), TOKEN);
        let args = json!({"word": "플릿", "kind": "keep", "sentence": "문장",
                          "plain": null, "reader": null, "layer": null, "suggested_by": null});
        let r = rresult(&mut server, "suggest_term", args);
        assert!(r.get("isError").is_none(), "{r}");
        let issues = fake.issues();
        let d = issues[0]["description"].as_str().unwrap();
        assert_eq!(field(d, "reader"), "");
        assert_eq!(field(d, "plain"), "");
    }

    #[test]
    fn the_issue_body_carries_no_token_and_no_source_column() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&fake.url(), cache.path(), TOKEN);
        // A sentence (and a word, for the title) pasted with the token in it.
        let mut args = suggest_args();
        args["word"] = json!(format!("플릿 {TOKEN}"));
        args["sentence"] = json!(format!("플릿 전체를 점검했다 {TOKEN}"));
        let r = rresult(&mut server, "suggest_term", args);
        assert!(r.get("isError").is_none(), "{r}");
        let issue = &fake.issues()[0];
        let posted = issue.to_string();
        assert!(!posted.contains(TOKEN), "{posted}");
        assert!(!posted.contains("source"), "{posted}");
        let d = issue["description"].as_str().unwrap();
        assert_eq!(field(d, "sentence"), "플릿 전체를 점검했다 ****");
        assert_eq!(issue["title"], "suggestion: 플릿 **** (replace)");
        no_token_on_stderr(&server);
    }

    #[test]
    fn stdout_carries_only_protocol_when_gitlab_is_down() {
        let cache = TempDir::new().unwrap();
        let (mut server, _home) = start(&closed_port_url(), cache.path(), TOKEN);
        // `Server` fails the test on any stdout line that is not a JSON-RPC message.
        rresult(&mut server, "check_text", json!({"text": "플릿"}));
        rresult(&mut server, "list_readers", json!({}));
        let reply = rprompt(&mut server, json!({}));
        assert_eq!(reply["error"]["code"], -32603, "{reply}");
        let r = server.request(5, "tools/list", json!({}));
        assert!(r["result"]["tools"].is_array());
    }
}

/// `demo_config` plus the register pack `public` (named) and the English pack `en`.
fn register_config(home: &Path) {
    demo_config(home);
    let dir = common::at(home, ".config/silverplate");
    fs::write(
        dir.join("config.toml"),
        "default_packs = [\"packs/demo\", \"packs/en\"]\nnamed_packs = [\"packs/public\"]\n",
    )
    .unwrap();
    fs::create_dir_all(common::at(&dir, "packs/public")).unwrap();
    fs::write(
        common::at(&dir, "packs/public/pack.toml"),
        "name = \"public\"\nregister = true\nlanguage = \"ko\"\nlists = [\"terms.csv\"]\n",
    )
    .unwrap();
    fs::write(
        common::at(&dir, "packs/public/terms.csv"),
        "term,regex,gloss,action\n\"명령 (~십시오)\",\"[가-힣]+십시오(?![.!]?[”\"\"’'」』])\",,replace\n",
    )
    .unwrap();
    fs::create_dir_all(common::at(&dir, "packs/en")).unwrap();
    fs::write(
        common::at(&dir, "packs/en/pack.toml"),
        "name = \"en\"\nlanguage = \"en\"\nlists = [\"terms.csv\"]\n",
    )
    .unwrap();
    fs::write(
        common::at(&dir, "packs/en/terms.csv"),
        "term,regex,gloss,action\nutilize,,use,replace\n",
    )
    .unwrap();
}

#[test]
fn check_text_with_packs_and_language() {
    let home = TempDir::new().unwrap();
    register_config(home.path());
    let mut server = started(home.path());
    let text = "범위를 적으십시오.";
    let r = result(&mut server, "check_text", json!({"text": text, "packs": "public"}));
    let findings = r["structuredContent"]["findings"].as_array().unwrap();
    assert!(findings.iter().any(|f| f["term"] == "명령 (~십시오)"), "{r}");
    let r = result(&mut server, "check_text", json!({"text": text}));
    assert_eq!(r["structuredContent"]["clean"], true, "{r}");
    let r = result(
        &mut server,
        "check_text",
        json!({"text": text, "packs": "public", "language": "en"}),
    );
    let findings = r["structuredContent"]["findings"].as_array().unwrap();
    assert!(!findings.iter().any(|f| f["term"] == "명령 (~십시오)"), "{r}");
    // A pack the caller chose for the other language is named, never dropped silently.
    let left_out = "pack `public` is for Korean documents and this document is English; its rows \
                    and guidance were not used";
    assert_eq!(r["structuredContent"]["warnings"], json!([left_out]), "{r}");
    let text = r["content"][0]["text"].as_str().unwrap();
    assert!(text.ends_with(&format!("warning: {left_out}\n")), "{text}");
    let r = result(
        &mut server,
        "check_text",
        json!({"text": "We utilize it.", "language": "en"}),
    );
    assert_eq!(r["structuredContent"]["findings"][0]["term"], "utilize", "{r}");
    let message = tool_error(&mut server, "check_text", json!({"text": text, "language": "fr"}));
    assert!(message.contains("language must be ko or en"), "{message}");
    let message = tool_error(&mut server, "check_text", json!({"text": text, "packs": "nope"}));
    assert!(message.contains("unknown pack `nope`"), "{message}");
}

#[test]
fn a_broken_project_file_is_reported_without_the_input_name() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let proj = home.path().join("proj");
    fs::create_dir_all(&proj).unwrap();
    let file = proj.join(".silverplate.toml");
    fs::write(&file, "language = \"kr\"\n").unwrap();
    let doc = proj.join("a.md");
    fs::write(&doc, "플릿\n").unwrap();
    let want = format!("{}: language must be ko or en", file.display());
    let mut server = started(home.path());
    let dir = proj.to_str().unwrap();
    for args in [
        json!({"text": "플릿", "project_dir": dir}),
        json!({"text": "플릿", "project_dir": dir, "language": "ko"}),
    ] {
        assert_eq!(tool_error(&mut server, "check_text", args), want);
    }
    let message = tool_error(&mut server, "check_file", json!({"path": doc.to_str().unwrap()}));
    assert!(
        message.ends_with(&common::native("/.silverplate.toml: language must be ko or en")) && !message.contains("a.md"),
        "{message}"
    );
}

#[test]
fn check_text_reports_markup() {
    let home = TempDir::new().unwrap();
    demo_config(home.path());
    let mut server = started(home.path());
    let r = result(
        &mut server,
        "check_text",
        json!({"text": "범위는 [3~6]이고 상한은 [4~15]이다."}),
    );
    let findings = r["structuredContent"]["findings"].as_array().unwrap();
    assert!(
        findings.iter().any(|f| f["kind"] == "markup" && f["term"] == "~"),
        "{r}"
    );
}

#[test]
fn check_file_uses_the_folders_chosen_packs() {
    let home = TempDir::new().unwrap();
    register_config(home.path());
    let dir = home.path().join("docs");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(".silverplate.toml"), "chosen_packs = [\"public\"]\n").unwrap();
    let doc = dir.join("a.md");
    fs::write(&doc, "범위를 적으십시오.\n").unwrap();
    let mut server = started(home.path());
    let path = doc.to_str().unwrap();
    let r = result(&mut server, "check_file", json!({"path": path}));
    let findings = r["structuredContent"]["findings"].as_array().unwrap();
    assert!(findings.iter().any(|f| f["term"] == "명령 (~십시오)"), "{r}");
    let message = tool_error(&mut server, "check_file", json!({"path": path, "language": "fr"}));
    assert!(message.contains("language must be ko or en"), "{message}");
}

/// `mcp --lists-dir`: the word lists come from one folder that is never written to, and the
/// writer's own rows from the user folder.
mod lists_folder {
    use super::*;
    use crate::common::fake_gitlab::FakeGitlab;
    use std::collections::BTreeMap;

    /// A lists folder under `root`: default pack `demo` (플릿 → 전장비) and the pack chosen by
    /// name `public` (레버리지 → 활용).
    pub(super) fn lists_folder(root: &Path) -> PathBuf {
        let dir = root.join("lists");
        fs::create_dir_all(common::at(&dir, "packs/demo")).unwrap();
        fs::create_dir_all(common::at(&dir, "packs/public")).unwrap();
        fs::write(
            dir.join("config.toml"),
            "default_packs = [\"packs/demo\"]\nnamed_packs = [\"packs/public\"]\n",
        )
        .unwrap();
        fs::write(common::at(&dir, "packs/demo/pack.toml"), "name = \"demo\"\nlists = [\"terms.csv\"]\n")
            .unwrap();
        fs::write(
            common::at(&dir, "packs/demo/terms.csv"),
            "term,regex,gloss,action,source\n플릿,,전장비,replace,t\n",
        )
        .unwrap();
        fs::write(
            common::at(&dir, "packs/public/pack.toml"),
            "name = \"public\"\nlists = [\"terms.csv\"]\n",
        )
        .unwrap();
        fs::write(
            common::at(&dir, "packs/public/terms.csv"),
            "term,regex,gloss,action,source\n레버리지,,활용,replace,t\n",
        )
        .unwrap();
        dir
    }

    pub(super) fn started_with_lists(home: &Path, lists: &Path) -> Server {
        let mut server = Server::start_with_lists(home, lists);
        server.initialize("2025-11-25");
        server
    }

    fn terms(r: &Value) -> Vec<String> {
        r["structuredContent"]["findings"]
            .as_array()
            .unwrap_or_else(|| panic!("no findings: {r}"))
            .iter()
            .map(|f| f["term"].as_str().unwrap().to_string())
            .collect()
    }

    /// Every path under `dir` with its bytes (a folder has none).
    fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        let mut found = BTreeMap::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for entry in fs::read_dir(&d).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    found.insert(path.clone(), None);
                    todo.push(path);
                } else {
                    found.insert(path.clone(), Some(fs::read(&path).unwrap()));
                }
            }
        }
        found
    }

    #[test]
    fn with_a_lists_folder_the_lists_come_from_it_and_the_rows_from_the_user_folder() {
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        // A hand-made setup in the user folder: its own default pack, and a personal row.
        let user = common::at(home.path(), ".config/silverplate");
        fs::create_dir_all(common::at(&user, "packs/mine")).unwrap();
        fs::write(user.join("config.toml"), "default_packs = [\"packs/mine\"]\n").unwrap();
        fs::write(common::at(&user, "packs/mine/pack.toml"), "name = \"mine\"\nlists = [\"terms.csv\"]\n")
            .unwrap();
        fs::write(
            common::at(&user, "packs/mine/terms.csv"),
            "term,regex,gloss,action,source\n커밋,,,explain,t\n",
        )
        .unwrap();
        fs::create_dir_all(user.join("personal")).unwrap();
        fs::write(
            common::at(&user, "personal/terms.csv"),
            "term,regex,gloss,action,source\n전장비,,,keep,t\n",
        )
        .unwrap();
        let mut server = started_with_lists(home.path(), &lists);
        let r = result(&mut server, "check_text", json!({"text": "플릿 커밋 전장비\n"}));
        assert_eq!(terms(&r), ["플릿"], "{r}");
    }

    #[test]
    fn with_a_lists_folder_the_user_folders_config_and_readers_are_ignored() {
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        let user = common::at(home.path(), ".config/silverplate");
        fs::create_dir_all(common::at(&user, "readers/pe")).unwrap();
        fs::write(user.join("config.toml"), "this is = not [valid toml\n").unwrap();
        fs::write(
            common::at(&user, "readers/pe/pack.toml"),
            "name = \"pe\"\ndisplay_name = \"PE\"\nlists = []\n",
        )
        .unwrap();
        let mut server = started_with_lists(home.path(), &lists);
        let r = result(&mut server, "check_text", json!({"text": "플릿 점검\n"}));
        assert!(r.get("isError").is_none(), "{r}");
        assert_eq!(terms(&r), ["플릿"], "{r}");
        let r = result(&mut server, "list_readers", json!({}));
        assert_eq!(r["content"][0]["text"], "no readers configured", "{r}");
        let message =
            tool_error(&mut server, "check_text", json!({"text": "플릿", "reader": "pe"}));
        assert!(message.contains("unknown reader"), "{message}");
    }

    #[test]
    fn nothing_is_written_into_the_lists_folder() {
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        let before = snapshot(&lists);
        let mut server = started_with_lists(home.path(), &lists);
        result(&mut server, "check_text", json!({"text": "플릿 점검\n"}));
        let r = result(
            &mut server,
            "add_personal_row",
            json!({"term": "플릿", "kind": "keep", "all": true, "write": true}),
        );
        assert!(r.get("isError").is_none(), "{r}");
        let r = result(&mut server, "remove_personal_row", json!({"term": "플릿", "all": true}));
        assert!(r.get("isError").is_none(), "{r}");
        let r = result(&mut server, "record_summary", json!({}));
        assert!(r.get("isError").is_none(), "{r}");
        assert_eq!(snapshot(&lists), before);
        // The row went to the user folder (the file stays, with its header, after the remove).
        assert!(common::at(home.path(), ".config/silverplate/personal/terms.csv").exists());
    }

    #[test]
    fn with_a_lists_folder_no_request_reaches_a_packs_repo() {
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        let cache = TempDir::new().unwrap();
        let fake = FakeGitlab::start("acme/lists");
        let mut command = Server::lists_command(home.path());
        command
            .env("SILVERPLATE_PACKS_URL", fake.url())
            .env("SILVERPLATE_PACKS_TOKEN", "t")
            .env("SILVERPLATE_CACHE_DIR", cache.path());
        let mut server = Server::spawn_with(command, &[
            std::ffi::OsString::from("--lists-dir"),
            lists.as_os_str().to_os_string(),
        ]);
        server.initialize("2025-11-25");
        let r = result(&mut server, "check_text", json!({"text": "플릿 점검\n"}));
        assert_eq!(terms(&r), ["플릿"], "{r}");
        let r = result(&mut server, "writing_guide", json!({"language": "ko"}));
        assert!(r.get("isError").is_none(), "{r}");
        let r = result(
            &mut server,
            "add_personal_row",
            json!({"term": "플릿", "kind": "keep", "all": true, "write": true}),
        );
        assert!(r.get("isError").is_none(), "{r}");
        // The tool that sends a suggestion is not there at all.
        let reply = call(
            &mut server,
            "suggest_term",
            json!({"word": "플릿", "kind": "keep", "sentence": "플릿 문장"}),
        );
        assert!(reply["error"]["message"].as_str().unwrap().contains("unknown tool"), "{reply}");
        assert!(fake.requests().is_empty(), "{:?}", fake.requests());
    }

    #[test]
    fn with_a_lists_folder_nothing_speaks_of_sending_a_suggestion() {
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        let mut server = Server::start_with_lists(home.path(), &lists);
        let init = server.initialize("2025-11-25");
        let instructions = init["result"]["instructions"].as_str().unwrap();
        assert!(!instructions.contains("suggest"), "{instructions}");
        assert!(!instructions.contains("packs repo"), "{instructions}");
        // The sentences before and after the one left out are whole.
        assert!(
            instructions.contains(
                "same text from the writing_guide tool. When the user disagrees with a finding, \
                 preview a personal row with add_personal_row and add it only after their yes. \
                 The writer may have packs of their own"
            ),
            "{instructions}"
        );
        let list = server.request(2, "tools/list", json!({}));
        let tools = list["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            [
                "check_text",
                "check_file",
                "list_readers",
                "writing_guide",
                "add_personal_row",
                "list_personal_rows",
                "remove_personal_row",
                "record_summary",
                "list_packs",
                "scan_voice"
            ]
        );
        for tool in tools {
            let text = tool.to_string();
            assert!(!text.contains("packs repo") && !text.contains("suggest"), "{text}");
        }
    }

    #[test]
    fn own_pack_rows_write_nothing_into_the_lists_folder() {
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        let before = snapshot(&lists);
        let mut server = started_with_lists(home.path(), &lists);
        let row = json!({"term": "플릿", "kind": "keep", "pack": "blog", "pack_name": "블로그",
                         "preview_text": "플릿 점검", "write": true});
        for (tool, arguments) in [
            ("add_personal_row", row),
            ("check_text", json!({"text": "플릿 점검", "packs": "public,blog"})),
            ("list_packs", json!({})),
            ("list_personal_rows", json!({"pack": "blog"})),
            ("remove_personal_row", json!({"term": "플릿", "pack": "blog"})),
        ] {
            let r = result(&mut server, tool, arguments);
            assert!(r.get("isError").is_none(), "{tool}: {r}");
        }
        assert_eq!(snapshot(&lists), before);
    }

    #[test]
    fn a_lists_folder_without_a_config_stops_the_server() {
        let home = TempDir::new().unwrap();
        let empty = TempDir::new().unwrap();
        let mut server = Server::start_with_lists(home.path(), empty.path());
        let deadline = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(status) = server.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "the server did not stop within 5 seconds");
            thread::sleep(Duration::from_millis(20));
        };
        assert!(!status.success(), "{status:?}");
        assert!(server.stderr_text().contains("config.toml"), "{}", server.stderr_text());
    }
}

mod own_packs {
    use super::lists_folder::{lists_folder, started_with_lists};
    use super::*;

    fn terms(r: &Value) -> Vec<String> {
        r["structuredContent"]["findings"]
            .as_array()
            .unwrap_or_else(|| panic!("no findings: {r}"))
            .iter()
            .map(|f| f["term"].as_str().unwrap().to_string())
            .collect()
    }

    /// The `packs` of `list_packs` that are the writer's own.
    fn own(server: &mut Server) -> Vec<Value> {
        let r = result(server, "list_packs", json!({}));
        r["structuredContent"]["packs"]
            .as_array()
            .unwrap_or_else(|| panic!("no packs: {r}"))
            .iter()
            .filter(|p| p["own"] == true)
            .cloned()
            .collect()
    }

    fn packs_dir(home: &Path) -> PathBuf {
        common::at(home, ".config/silverplate/personal/packs")
    }

    #[test]
    fn an_own_pack_is_made_by_its_first_row_used_listed_and_removed_with_its_last_row() {
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        let mut server = started_with_lists(home.path(), &lists);
        let r = result(&mut server, "list_packs", json!({}));
        assert_eq!(
            r["structuredContent"]["packs"],
            json!([{"id": "public", "name": "public", "own": false, "language": null}]),
            "{r}"
        );
        assert_eq!(
            r["content"][0]["text"],
            "Packs chosen by name:\npublic — public\nYou have no packs of your own yet.",
            "{r}"
        );

        let row = json!({"term": "플릿", "kind": "keep", "pack": "blog", "pack_name": "블로그",
                         "preview_text": "플릿 점검"});
        let r = result(&mut server, "add_personal_row", row.clone());
        assert!(r.get("isError").is_none(), "{r}");
        let s = &r["structuredContent"];
        assert_eq!(s["written"], false, "{r}");
        assert_eq!(s["scope"], "pack:blog", "{r}");
        assert_eq!(s["pack"], json!({"id": "blog", "name": "블로그", "new": true}), "{r}");
        assert_eq!((&s["before"], &s["after"]), (&json!(1), &json!(0)), "{r}");
        let text = r["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains(
                " for your pack `blog` (\"블로그\"); the pack does not exist yet, and adding \
                 this row creates it"
            ),
            "{text}"
        );
        assert!(!packs_dir(home.path()).exists());

        let mut write = row.clone();
        write["write"] = json!(true);
        let r = result(&mut server, "add_personal_row", write);
        assert!(r.get("isError").is_none(), "{r}");
        assert_eq!(r["structuredContent"]["written"], true, "{r}");
        assert_eq!(r["structuredContent"]["pack"]["new"], true, "{r}");

        let r = result(&mut server, "check_text", json!({"text": "플릿 점검", "packs": "blog"}));
        assert!(terms(&r).is_empty(), "{r}");
        let r = result(&mut server, "check_text", json!({"text": "플릿 점검"}));
        assert_eq!(terms(&r), ["플릿"], "{r}");
        // The guidance takes the pack's id too.
        let r = result(&mut server, "writing_guide", json!({"language": "ko", "packs": "blog"}));
        assert!(r.get("isError").is_none(), "{r}");

        assert_eq!(
            own(&mut server),
            [json!({"id": "blog", "name": "블로그", "own": true, "rows": 1})]
        );
        let r = result(&mut server, "list_packs", json!({}));
        assert_eq!(
            r["content"][0]["text"],
            "Packs chosen by name:\npublic — public\nYour own packs:\nblog — 블로그 (1 row)",
            "{r}"
        );
        // A second row is no new pack, and the preview counts with the pack in effect.
        let r = result(
            &mut server,
            "add_personal_row",
            json!({"term": "플릿", "kind": "explain", "pack": "blog", "preview_text": "플릿 점검"}),
        );
        assert_eq!(
            r["structuredContent"]["pack"],
            json!({"id": "blog", "name": "블로그", "new": false}),
            "{r}"
        );
        assert_eq!(r["structuredContent"]["before"], 0, "{r}");
        let text = r["content"][0]["text"].as_str().unwrap();
        assert!(text.ends_with(" for your pack `blog` (\"블로그\")"), "{text}");

        let r = result(&mut server, "list_personal_rows", json!({"pack": "blog"}));
        let rows = r["structuredContent"]["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 1, "{r}");
        assert_eq!(rows[0]["scope"], "pack:blog", "{r}");
        let message = tool_error(&mut server, "list_personal_rows", json!({"pack": "nope"}));
        assert_eq!(message, "unknown pack `nope`; your own packs: blog");

        let r = result(&mut server, "remove_personal_row", json!({"term": "플릿", "pack": "blog"}));
        assert!(r.get("isError").is_none(), "{r}");
        assert_eq!(r["structuredContent"]["pack_removed"], true, "{r}");
        assert!(
            r["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("; your pack `blog` had no rows left and was removed"),
            "{r}"
        );
        assert!(own(&mut server).is_empty());
        assert!(!packs_dir(home.path()).join("blog").exists());
        let message =
            tool_error(&mut server, "remove_personal_row", json!({"term": "플릿", "pack": "blog"}));
        assert_eq!(message, "unknown pack `blog`; you have no packs of your own yet");
    }

    #[test]
    fn a_keep_row_in_an_own_pack_silences_a_free_list_finding() {
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        let mut server = started_with_lists(home.path(), &lists);
        let r = result(
            &mut server,
            "add_personal_row",
            json!({"term": "레버리지", "kind": "keep", "pack": "talk", "pack_name": "research talk",
                   "write": true}),
        );
        assert!(r.get("isError").is_none(), "{r}");
        let r = result(&mut server, "check_text", json!({"text": "레버리지", "packs": "public,talk"}));
        assert!(terms(&r).is_empty(), "{r}");
        let r = result(&mut server, "check_text", json!({"text": "레버리지", "packs": "public"}));
        assert_eq!(terms(&r), ["레버리지"], "{r}");
    }

    #[test]
    fn a_preview_counts_with_the_packs_the_draft_is_checked_with() {
        // 레버리지 is found only with the pack `public`; the row is for the own pack `talk`.
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        let mut server = started_with_lists(home.path(), &lists);
        let row = json!({"term": "레버리지", "kind": "keep", "pack": "talk", "pack_name": "발표",
                         "preview_text": "레버리지 효과", "packs": "public"});
        let r = result(&mut server, "add_personal_row", row.clone());
        assert!(r.get("isError").is_none(), "{r}");
        let s = &r["structuredContent"];
        assert_eq!((&s["before"], &s["after"]), (&json!(1), &json!(0)), "{r}");
        assert!(
            r["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("preview: 1 findings of \"레버리지\" in <text> would be removed"),
            "{r}"
        );
        // Without `packs` the preview counts what a check without them finds: nothing.
        let mut alone = row.clone();
        alone.as_object_mut().unwrap().remove("packs");
        let r = result(&mut server, "add_personal_row", alone);
        assert_eq!(r["structuredContent"]["before"], 0, "{r}");
        // An unknown pack is refused, as a check refuses it.
        let mut unknown = row.clone();
        unknown["packs"] = json!("nope");
        let message = tool_error(&mut server, "add_personal_row", unknown);
        assert!(message.starts_with("unknown pack `nope`"), "{message}");
        // The same holds once the pack exists, and for a row for all writing.
        let mut write = row.clone();
        write["write"] = json!(true);
        result(&mut server, "add_personal_row", write);
        let r = result(
            &mut server,
            "add_personal_row",
            json!({"term": "레버리지", "kind": "explain", "pack": "talk",
                   "preview_text": "레버리지 효과", "packs": "public,talk"}),
        );
        assert_eq!(r["structuredContent"]["before"], 0, "{r}");
        assert_eq!(r["structuredContent"]["after"], 1, "{r}");
        let r = result(
            &mut server,
            "add_personal_row",
            json!({"term": "레버리지", "kind": "keep", "all": true,
                   "preview_text": "레버리지 효과", "packs": "public"}),
        );
        assert_eq!((&r["structuredContent"]["before"], &r["structuredContent"]["after"]),
                   (&json!(1), &json!(0)), "{r}");
    }

    #[test]
    fn a_pack_whose_id_an_update_took_still_takes_rows() {
        // The user had `public` as their own before the lists brought a pack of that id.
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        let dir = packs_dir(home.path()).join("public");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("pack.toml"),
            "name = \"public\"\ndisplay_name = \"내 공개 글\"\nlists = [\"terms.csv\"]\n",
        )
        .unwrap();
        fs::write(dir.join("terms.csv"), "term,regex,gloss,action,source\n레버리지,,,keep,t\n").unwrap();
        let mut server = started_with_lists(home.path(), &lists);
        let r = result(
            &mut server,
            "add_personal_row",
            json!({"term": "플릿", "kind": "keep", "pack": "public", "write": true}),
        );
        assert!(r.get("isError").is_none(), "{r}");
        assert_eq!(r["structuredContent"]["pack"]["new"], false, "{r}");
        let r = result(&mut server, "check_text", json!({"text": "플릿 레버리지", "packs": "public"}));
        assert!(terms(&r).is_empty(), "{r}");
    }

    #[test]
    fn an_own_pack_cannot_take_the_id_of_a_pack_in_the_lists() {
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        let mut server = started_with_lists(home.path(), &lists);
        for id in ["public", "demo"] {
            let message = tool_error(
                &mut server,
                "add_personal_row",
                json!({"term": "플릿", "kind": "keep", "pack": id, "pack_name": "x", "write": true}),
            );
            assert_eq!(
                message,
                format!("{id} is the id of a pack in the word lists; choose another id")
            );
        }
        assert!(!packs_dir(home.path()).exists());
    }

    #[test]
    fn a_preview_for_a_new_pack_writes_nothing() {
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        let mut server = started_with_lists(home.path(), &lists);
        let r = result(
            &mut server,
            "add_personal_row",
            json!({"term": "플릿", "kind": "keep", "pack": "speech", "pack_name": "연설",
                   "preview_text": "플릿 점검"}),
        );
        assert!(r.get("isError").is_none(), "{r}");
        assert_eq!(r["structuredContent"]["pack"]["new"], true, "{r}");
        assert!(!common::at(home.path(), ".config/silverplate/personal").exists());
        // A new pack needs its name, in the preview too.
        let message = tool_error(
            &mut server,
            "add_personal_row",
            json!({"term": "플릿", "kind": "keep", "pack": "speech", "preview_text": "플릿 점검"}),
        );
        assert_eq!(message, "your pack `speech` does not exist yet; give pack_name to create it");
    }

    #[test]
    fn a_pack_name_with_quotes_round_trips_and_a_bad_id_is_refused() {
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        let mut server = started_with_lists(home.path(), &lists);
        let name = "블로그 \"초안\"";
        let r = result(
            &mut server,
            "add_personal_row",
            json!({"term": "플릿", "kind": "keep", "pack": "blog", "pack_name": name, "write": true}),
        );
        assert!(r.get("isError").is_none(), "{r}");
        assert_eq!(own(&mut server)[0]["name"], name);
        for id in ["My Blog", "블로그", "-x"] {
            let message = tool_error(
                &mut server,
                "add_personal_row",
                json!({"term": "플릿", "kind": "keep", "pack": id, "pack_name": "x", "write": true}),
            );
            assert_eq!(
                message,
                format!("{id} is not a pack id: use lowercase Latin letters, digits and hyphens")
            );
        }
        let message = tool_error(
            &mut server,
            "add_personal_row",
            json!({"term": "플릿", "kind": "keep", "pack": "talk", "pack_name": "a\nb", "write": true}),
        );
        assert!(message.contains("pack name"), "{message}");
        // An existing pack keeps its name.
        let message = tool_error(
            &mut server,
            "add_personal_row",
            json!({"term": "BH", "kind": "keep", "pack": "blog", "pack_name": "other", "write": true}),
        );
        assert!(message.contains("already exists, named \"블로그 \"초안\"\";"), "{message}");
        assert_eq!(own(&mut server).len(), 1);
    }

    #[test]
    fn a_row_is_for_a_reader_all_writing_or_one_pack() {
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        let mut server = started_with_lists(home.path(), &lists);
        for arguments in [
            json!({"term": "플릿", "kind": "keep", "write": true}),
            json!({"term": "플릿", "kind": "keep", "all": true, "pack": "blog", "pack_name": "b",
                   "write": true}),
        ] {
            let message = tool_error(&mut server, "add_personal_row", arguments);
            assert_eq!(message, "give reader, all or pack");
        }
        let message = tool_error(
            &mut server,
            "add_personal_row",
            json!({"term": "플릿", "kind": "keep", "all": true, "pack_name": "b", "write": true}),
        );
        assert_eq!(message, "pack_name goes with pack: give the id of the pack too");
        for arguments in [
            json!({"term": "플릿"}),
            json!({"term": "플릿", "all": true, "pack": "blog"}),
        ] {
            let message = tool_error(&mut server, "remove_personal_row", arguments);
            assert_eq!(message, "give reader, all or pack");
        }
        assert!(!common::at(home.path(), ".config/silverplate/personal").exists());
    }

    #[test]
    fn own_packs_work_in_a_fresh_home() {
        let home = TempDir::new().unwrap();
        let lists = TempDir::new().unwrap();
        let lists = lists_folder(lists.path());
        assert!(!home.path().join(".config").exists());
        let mut server = started_with_lists(home.path(), &lists);
        assert!(own(&mut server).is_empty());
        let r = result(
            &mut server,
            "add_personal_row",
            json!({"term": "플릿", "kind": "keep", "pack": "blog", "pack_name": "블로그",
                   "write": true}),
        );
        assert!(r.get("isError").is_none(), "{r}");
        let r = result(&mut server, "check_text", json!({"text": "플릿 점검", "packs": "blog"}));
        assert!(terms(&r).is_empty(), "{r}");
        assert_eq!(
            own(&mut server),
            [json!({"id": "blog", "name": "블로그", "own": true, "rows": 1})]
        );
        let r = result(&mut server, "list_personal_rows", json!({}));
        assert_eq!(r["structuredContent"]["rows"][0]["scope"], "pack:blog", "{r}");
    }

    #[test]
    fn unknown_pack_names_both_kinds() {
        let home = TempDir::new().unwrap();
        let lists = lists_folder(home.path());
        let mut server = started_with_lists(home.path(), &lists);
        let r = result(
            &mut server,
            "add_personal_row",
            json!({"term": "플릿", "kind": "keep", "pack": "blog", "pack_name": "블로그",
                   "write": true}),
        );
        assert!(r.get("isError").is_none(), "{r}");
        let message =
            tool_error(&mut server, "check_text", json!({"text": "플릿", "packs": "nope"}));
        assert_eq!(
            message,
            "unknown pack `nope`; packs chosen by name: public; your own packs: blog"
        );
    }

    #[test]
    fn without_a_lists_folder_the_tools_know_own_packs_too() {
        let home = TempDir::new().unwrap();
        demo_config(home.path());
        let mut server = Server::start(home.path());
        server.initialize("2025-11-25");
        let message = tool_error(
            &mut server,
            "add_personal_row",
            json!({"term": "플릿", "kind": "keep", "pack": "demo", "pack_name": "x", "write": true}),
        );
        assert_eq!(message, "demo is the id of a pack in the word lists; choose another id");
        let r = result(
            &mut server,
            "add_personal_row",
            json!({"term": "플릿", "kind": "keep", "pack": "blog", "pack_name": "블로그",
                   "write": true}),
        );
        assert!(r.get("isError").is_none(), "{r}");
        let r = result(&mut server, "check_text", json!({"text": "플릿 점검", "packs": "blog"}));
        assert!(terms(&r).is_empty(), "{r}");
        assert_eq!(own(&mut server).len(), 1);
    }
}

mod voice_tools {
    use super::*;
    use crate::lists_folder::started_with_lists;

    fn terms(r: &Value) -> Vec<String> {
        r["structuredContent"]["findings"]
            .as_array()
            .unwrap_or_else(|| panic!("no findings: {r}"))
            .iter()
            .map(|f| f["term"].as_str().unwrap().to_string())
            .collect()
    }

    fn write_voice_clusters(dir: &Path) {
        fs::create_dir_all(dir.join("voice")).unwrap();
        fs::write(
            dir.join("voice/en.csv"),
            "cluster,term,regex,note\n\
             en/give,give,\\bgiv(?:e|es|en|ing)\\b,plain\n\
             en/give,provide,\\bprovid(?:e[ds]?|ing)\\b,formal\n",
        )
        .unwrap();
    }

    #[test]
    fn scan_voice_works_locally_and_with_lists_dir_and_is_read_only() {
        let home = TempDir::new().unwrap();
        let corpus = home.path().join("corpus");
        fs::create_dir_all(&corpus).unwrap();
        for i in 1..=5 {
            fs::write(corpus.join(format!("p{i}.md")), "We give plain examples.\n").unwrap();
        }
        let draft_path = home.path().join("draft.md");
        fs::write(&draft_path, "We provided detailed notes.\n").unwrap();

        // Default local mode.
        demo_config(home.path());
        write_voice_clusters(&common::at(home.path(), ".config/silverplate"));
        let mut server = started(home.path());
        let tools = server.request(90, "tools/list", json!({}))["result"]["tools"]
            .as_array()
            .unwrap()
            .clone();
        let tool = tools.iter().find(|t| t["name"] == "scan_voice").unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert_eq!(tool["annotations"]["destructiveHint"], false);
        assert_eq!(tool["annotations"]["idempotentHint"], true);
        assert_eq!(tool["annotations"]["openWorldHint"], false);

        let r = result(
            &mut server,
            "scan_voice",
            json!({
                "paths": [corpus.to_str().unwrap()],
                "draft_path": draft_path.to_str().unwrap(),
            }),
        );
        assert!(r.get("isError").is_none(), "{r}");
        let sc = &r["structuredContent"];
        assert_eq!(sc["clusters_source"], "lists/voice");
        assert_eq!(sc["summary"]["en_docs"], 5);
        assert_eq!(sc["proposals"][0]["preferred"], "give");
        assert_eq!(sc["proposals"][0]["term"], "provide");
        assert_eq!(sc["proposals"][0]["draft_hits"][0]["matched"], "provided");
        assert_eq!(sc["proposals"][0]["draft_hits"][0]["line"], 1);
        assert!(!common::at(home.path(), ".config/silverplate/personal").exists());
        assert!(!common::at(home.path(), ".local/state/silverplate/record.jsonl").exists());

        // Relative path, empty paths, min_docs 0, non-int min_docs, both draft and draft_path, unknown key.
        for bad in [
            json!({"paths": ["relative/dir"]}),
            json!({"paths": []}),
            json!({"paths": [corpus.to_str().unwrap()], "min_docs": 0}),
            json!({"paths": [corpus.to_str().unwrap()], "min_docs": "4"}),
            json!({"paths": [corpus.to_str().unwrap()], "draft": "x", "draft_path": draft_path.to_str().unwrap()}),
            json!({"paths": [corpus.to_str().unwrap()], "extra": "x"}),
        ] {
            let msg = tool_error(&mut server, "scan_voice", bad.clone());
            assert!(!msg.is_empty(), "{bad}");
        }

        // End-to-end: scan_voice -> add_personal_row (preview then write) -> check_text.
        let rx = sc["proposals"][0]["regex"].as_str().unwrap().to_string();
        let gloss = sc["proposals"][0]["gloss"].as_str().unwrap().to_string();
        let bad_rx = tool_error(
            &mut server,
            "add_personal_row",
            json!({
                "term": "provide",
                "regex": "(unclosed",
                "kind": "replace",
                "plain": gloss,
                "pack": "my-voice",
                "pack_name": "My voice",
                "write": true,
            }),
        );
        assert!(bad_rx.contains("regex"), "{bad_rx}");
        let long_rx = tool_error(
            &mut server,
            "add_personal_row",
            json!({
                "term": "provide",
                "regex": "a".repeat(501),
                "kind": "replace",
                "plain": gloss,
                "pack": "my-voice",
                "pack_name": "My voice",
                "write": false,
                "preview_text": "We provided notes.",
            }),
        );
        assert!(long_rx.contains("500"), "{long_rx}");
        assert!(!common::at(home.path(), ".config/silverplate/personal/packs/my-voice").exists());

        let prev = result(
            &mut server,
            "add_personal_row",
            json!({
                "term": "provide",
                "regex": rx,
                "kind": "replace",
                "plain": gloss,
                "pack": "my-voice",
                "pack_name": "My voice",
                "preview_text": "We provided notes.",
                "write": false,
            }),
        );
        assert_eq!(prev["structuredContent"]["after"], 1, "{prev}");
        assert!(!common::at(home.path(), ".config/silverplate/personal/packs/my-voice").exists());

        let added = result(
            &mut server,
            "add_personal_row",
            json!({
                "term": "provide",
                "regex": rx,
                "kind": "replace",
                "plain": gloss,
                "pack": "my-voice",
                "pack_name": "My voice",
                "write": true,
            }),
        );
        assert_eq!(added["structuredContent"]["written"], true, "{added}");

        let checked = result(
            &mut server,
            "check_text",
            json!({"text": "We provided notes.", "packs": "my-voice", "language": "en"}),
        );
        assert_eq!(terms(&checked), ["provide"], "{checked}");

        // `--lists-dir` mode also exposes scan_voice and uses lists/voice.
        let home2 = TempDir::new().unwrap();
        let lists = home2.path().join("lists");
        fs::create_dir_all(lists.join("packs/demo")).unwrap();
        fs::write(lists.join("config.toml"), "default_packs = [\"packs/demo\"]\n").unwrap();
        fs::write(lists.join("packs/demo/pack.toml"), "name = \"demo\"\nlists = [\"terms.csv\"]\n").unwrap();
        fs::write(lists.join("packs/demo/terms.csv"), "term,regex,gloss,action\n플릿,,전장비,replace\n").unwrap();
        write_voice_clusters(&lists);
        let mut s2 = started_with_lists(home2.path(), &lists);
        let r2 = result(
            &mut s2,
            "scan_voice",
            json!({"paths": [corpus.to_str().unwrap()], "draft": "We provide more.\n"}),
        );
        assert_eq!(r2["structuredContent"]["proposals"][0]["draft_hits"][0]["matched"], "provide");
        let list_res = s2.request(91, "tools/list", json!({}))["result"]["tools"].to_string();
        assert!(!list_res.contains("packs repo") && !list_res.contains("suggest"), "{list_res}");
    }
}
