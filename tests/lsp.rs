use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_silverplate");
mod common;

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

const CSV: &str = "term,regex,gloss,action\n플릿,,전장비,replace\nBH-FDR,,,explain\n";

struct Server {
    child: Child,
    stdin: ChildStdin,
    frames: Receiver<Value>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(dir: &Path) -> Server {
        let mut command = Command::new(BIN);
        // Recording on whatever the shell running the tests has set: tests read the record.
        without_packs_vars(&mut command)
            .arg("lsp")
            .current_dir(dir)
            .env("XDG_CONFIG_HOME", dir.join("xdg"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("HOME", dir)
            .env_remove("SILVERPLATE_RECORD")
            .env_remove("SILVERPLATE_MODEL")
            .stderr(Stdio::null());
        Server::spawn(command)
    }

    /// Start the server from a prepared command (stdin and stdout are piped here).
    fn spawn(mut command: Command) -> Server {
        let mut child =
            common::spawn_retrying(command.stdin(Stdio::piped()).stdout(Stdio::piped()));
        let stdin = child.stdin.take().unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let (tx, frames) = mpsc::channel();
        thread::spawn(move || loop {
            let mut len = None;
            loop {
                let mut line = String::new();
                if out.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                let line = line.trim();
                if line.is_empty() {
                    break;
                }
                if let Some(n) = line.strip_prefix("Content-Length: ") {
                    len = n.parse::<usize>().ok();
                }
            }
            let mut body = vec![0; len.unwrap()];
            if out.read_exact(&mut body).is_err() {
                return;
            }
            if tx.send(serde_json::from_slice(&body).unwrap()).is_err() {
                return;
            }
        });
        Server {
            child,
            stdin,
            frames,
        }
    }

    fn send(&mut self, msg: Value) {
        let body = msg.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.stdin.flush().unwrap();
    }

    /// The next frame, or panic after 5 seconds.
    fn next(&self) -> Value {
        self.frames
            .recv_timeout(Duration::from_secs(5))
            .expect("no frame within 5 seconds")
    }

    /// Frames up to and including the first one with `method`.
    fn until_method(&self, method: &str) -> (Vec<Value>, Value) {
        let mut before = Vec::new();
        loop {
            let f = self.next();
            if f["method"] == method {
                return (before, f);
            }
            before.push(f);
        }
    }

    /// The server's exit code, or `None` if it is still running after 5 seconds.
    fn exit_code(&mut self) -> Option<i32> {
        for _ in 0..100 {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            thread::sleep(Duration::from_millis(50));
        }
        None
    }

    fn handshake(&mut self) {
        self.handshake_with(None);
    }

    fn handshake_with(&mut self, options: Option<Value>) {
        let mut params = json!({"capabilities":{}});
        if let Some(options) = options {
            params["initializationOptions"] = options;
        }
        self.send(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":params}));
        let reply = self.next();
        assert_eq!(reply["id"], 1);
        let sync = &reply["result"]["capabilities"]["textDocumentSync"];
        assert_eq!(sync["openClose"], true);
        assert_eq!(sync["change"], 1);
        assert_eq!(sync["save"]["includeText"], false);
        self.send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}));
    }

    fn open(&mut self, path: &Path, text: &str) -> String {
        let uri = url::Url::from_file_path(path).unwrap().to_string();
        self.open_uri(&uri, text);
        uri
    }

    fn open_uri(&mut self, uri: &str, text: &str) {
        self.send(
            json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
            "textDocument":{"uri":uri,"languageId":"markdown","version":1,"text":text}}}),
        );
    }

    /// The diagnostics of the next publish, as (start line, start char, end char, code).
    fn next_diagnostics(&self) -> Vec<(u64, u64, u64, String)> {
        let (_, p) = self.until_method("textDocument/publishDiagnostics");
        p["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                let r = &d["range"];
                (
                    r["start"]["line"].as_u64().unwrap(),
                    r["start"]["character"].as_u64().unwrap(),
                    r["end"]["character"].as_u64().unwrap(),
                    d["code"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }
}

/// A folder with no project file, whose user config loads the list as a default pack.
fn default_pack_only() -> TempDir {
    let dir = TempDir::new().unwrap();
    let cfg = common::at(dir.path(), "xdg/silverplate");
    fs::create_dir_all(common::at(&cfg, "packs/demo")).unwrap();
    fs::write(
        cfg.join("config.toml"),
        "default_packs = [\"packs/demo\"]\n",
    )
    .unwrap();
    fs::write(
        common::at(&cfg, "packs/demo/pack.toml"),
        "name = \"demo\"\nlists = [\"t.csv\"]\n",
    )
    .unwrap();
    fs::write(common::at(&cfg, "packs/demo/t.csv"), CSV).unwrap();
    dir
}

fn project(config: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("xdg")).unwrap();
    fs::write(dir.path().join(".silverplate.toml"), config).unwrap();
    fs::write(dir.path().join("t.csv"), CSV).unwrap();
    dir
}

#[test]
fn an_english_document_gets_no_korean_rows() {
    let dir = default_pack_only();
    let pack = common::at(dir.path(), "xdg/silverplate/packs/demo");
    fs::write(
        pack.join("pack.toml"),
        "name = \"demo\"\nlanguage = \"ko\"\nlists = [\"t.csv\"]\n",
    )
    .unwrap();
    fs::write(pack.join("t.csv"), "term,regex,gloss,action\nValidation,,검증,replace\n").unwrap();
    let mut s = Server::start(dir.path());
    s.handshake();
    s.open(&dir.path().join("en.md"), "We ran the Validation set.");
    assert!(s.next_diagnostics().is_empty());
    s.open(&dir.path().join("ko.md"), "Validation 결과를 확인했다.");
    assert_eq!(s.next_diagnostics().len(), 1);
    s.open(
        &dir.path().join("notes.txt"),
        "Validation 결과: 범위는 [3~6]이고 상한은 [4~15]이다.",
    );
    let found = s.next_diagnostics();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].3, "replace");
}

#[test]
fn runtime_match_failure_is_visible_and_not_clean() {
    let dir = default_pack_only();
    fs::write(common::at(dir.path(), "xdg/silverplate/packs/demo/t.csv"),
        "term,regex,gloss,action\nprobe,^(a|aa)+\\1$,plain,replace\n").unwrap();
    let mut s = Server::start(dir.path());
    s.handshake();
    s.open(&dir.path().join("draft.md"), &format!("{}!", "a".repeat(40)));
    let frame = s.next();
    assert_eq!(frame["method"], "window/showMessage", "{frame}");
    assert!(frame["params"]["message"].as_str().unwrap().contains("probe"));
    // A following request is a barrier: no diagnostics may precede its reply.
    s.send(json!({"jsonrpc":"2.0","id":9,"method":"unknown","params":{}}));
    assert_eq!(s.next()["id"], 9);
}

#[test]
fn korean_terms_get_utf16_ranges() {
    let dir = project("default_packs = false\nterms = [\"t.csv\"]\n");
    let mut s = Server::start(dir.path());
    s.handshake();
    s.open(
        &dir.path().join("doc.md"),
        "😀 플릿 확인 플릿\nBH-FDR 썼다\nBH-FDR 또",
    );
    let (_, p) = s.until_method("textDocument/publishDiagnostics");
    let got: Vec<(u64, u64, u64, u64, &str, u64)> = p["params"]["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            let r = &d["range"];
            (
                r["start"]["line"].as_u64().unwrap(),
                r["start"]["character"].as_u64().unwrap(),
                r["end"]["line"].as_u64().unwrap(),
                r["end"]["character"].as_u64().unwrap(),
                d["code"].as_str().unwrap(),
                d["severity"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (0, 3, 0, 5, "replace", 2),
            (0, 9, 0, 11, "replace", 2),
            (1, 0, 1, 6, "unexplained", 3),
        ]
    );
}

#[test]
fn a_broken_list_shows_an_error_and_publishes_nothing() {
    let dir = project("packs = [\"missing\"]\n");
    let mut s = Server::start(dir.path());
    s.handshake();
    s.open(&dir.path().join("doc.md"), "플릿 확인");
    let (before, msg) = s.until_method("window/showMessage");
    assert_eq!(msg["params"]["type"], 1);
    assert!(before
        .iter()
        .all(|f| f["method"] != "textDocument/publishDiagnostics"));
    s.send(json!({"jsonrpc":"2.0","id":2,"method":"shutdown"}));
    loop {
        let f = s.next();
        assert_ne!(f["method"], "textDocument/publishDiagnostics");
        if f["id"] == 2 {
            break;
        }
    }
}

#[test]
fn closing_clears_diagnostics() {
    let dir = project("default_packs = false\nterms = [\"t.csv\"]\n");
    let mut s = Server::start(dir.path());
    s.handshake();
    let uri = s.open(&dir.path().join("doc.md"), "플릿 확인");
    let (_, first) = s.until_method("textDocument/publishDiagnostics");
    assert_eq!(first["params"]["diagnostics"].as_array().unwrap().len(), 1);
    s.send(
        json!({"jsonrpc":"2.0","method":"textDocument/didClose","params":{
        "textDocument":{"uri":uri}}}),
    );
    let (_, cleared) = s.until_method("textDocument/publishDiagnostics");
    assert_eq!(cleared["params"]["diagnostics"], json!([]));
}

#[test]
fn a_repeated_list_error_is_shown_again_after_recovery() {
    let good = "default_packs = false\nterms = [\"t.csv\"]\n";
    let bad = "packs = [\"missing\"]\n";
    let dir = project(good);
    let mut s = Server::start(dir.path());
    s.handshake();
    let path = dir.path().join("doc.md");
    let uri = s.open(&path, "플릿 확인");
    s.until_method("textDocument/publishDiagnostics");
    let change = |s: &mut Server, config: &str, method: &str| {
        fs::write(dir.path().join(".silverplate.toml"), config).unwrap();
        s.send(
            json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
            "textDocument":{"uri":uri,"version":2},
            "contentChanges":[{"text":"플릿 확인"}]}}),
        );
        let (_, f) = s.until_method(method);
        f
    };
    let shown = change(&mut s, bad, "window/showMessage");
    assert_eq!(shown["params"]["type"], 1);
    change(&mut s, good, "textDocument/publishDiagnostics");
    let again = change(&mut s, bad, "window/showMessage");
    assert_eq!(again["params"]["type"], 1);
}

#[test]
fn every_document_gets_its_own_error_when_the_config_is_missing() {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("xdg")).unwrap();
    let mut s = Server::start(dir.path());
    s.handshake();
    s.open(&dir.path().join("a.md"), "플릿 확인");
    s.open(&dir.path().join("b.md"), "플릿 확인");
    let mut errors = 0;
    s.send(json!({"jsonrpc":"2.0","id":2,"method":"shutdown"}));
    loop {
        let f = s.next();
        assert_ne!(f["method"], "textDocument/publishDiagnostics");
        if f["method"] == "window/showMessage" {
            assert_eq!(f["params"]["type"], 1);
            errors += 1;
        }
        if f["id"] == 2 {
            break;
        }
    }
    assert_eq!(errors, 2);
}

#[test]
fn a_malformed_notification_does_not_end_the_server() {
    let dir = project("default_packs = false\nterms = [\"t.csv\"]\n");
    let mut s = Server::start(dir.path());
    s.handshake();
    s.send(json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"nope":1}}));
    let (_, log) = s.until_method("window/logMessage");
    assert_eq!(log["params"]["type"], 1);
    s.open(&dir.path().join("doc.md"), "플릿 확인");
    let (_, p) = s.until_method("textDocument/publishDiagnostics");
    assert_eq!(p["params"]["diagnostics"].as_array().unwrap().len(), 1);
}

#[test]
fn html_with_lone_cr_line_ends_keeps_its_unexplained_diagnostic() {
    let dir = project("default_packs = false\nterms = [\"t.csv\"]\n");
    let mut s = Server::start(dir.path());
    s.handshake();
    s.open(
        &dir.path().join("doc.html"),
        "<h1>제목</h1>\r<p>BH-FDR 썼다</p>\r",
    );
    let (_, p) = s.until_method("textDocument/publishDiagnostics");
    let d = &p["params"]["diagnostics"];
    assert_eq!(d.as_array().unwrap().len(), 1);
    assert_eq!(d[0]["code"], "unexplained");
    assert_eq!(d[0]["range"]["start"], json!({"line":1,"character":3}));
}

#[test]
fn require_project_skips_documents_outside_an_opted_in_folder() {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("xdg")).unwrap();
    let mut s = Server::start(dir.path());
    s.handshake_with(Some(json!({"requireProject": true})));
    let uri = s.open(&dir.path().join("doc.md"), "플릿 확인");
    let (before, p) = s.until_method("textDocument/publishDiagnostics");
    assert_eq!(p["params"]["uri"], uri);
    assert_eq!(p["params"]["diagnostics"], json!([]));
    assert!(
        before.iter().all(|f| f["method"] != "window/showMessage"),
        "unexpected message: {before:?}"
    );
}

#[test]
fn require_project_still_checks_opted_in_documents() {
    let dir = project("default_packs = false\nterms = [\"t.csv\"]\n");
    let mut s = Server::start(dir.path());
    s.handshake_with(Some(json!({"requireProject": true})));
    s.open(&dir.path().join("doc.md"), "플릿 확인");
    let (_, p) = s.until_method("textDocument/publishDiagnostics");
    let d = p["params"]["diagnostics"].as_array().unwrap();
    assert_eq!(d.len(), 1);
    assert_eq!(d[0]["code"], "replace");
}

#[test]
fn exit_after_shutdown_ends_the_server_with_code_0() {
    let dir = project("default_packs = false\nterms = [\"t.csv\"]\n");
    let mut s = Server::start(dir.path());
    s.handshake();
    s.send(json!({"jsonrpc":"2.0","id":2,"method":"shutdown"}));
    while s.next()["id"] != 2 {}
    s.send(json!({"jsonrpc":"2.0","method":"exit"}));
    assert_eq!(s.exit_code(), Some(0));
}

#[test]
fn exit_without_shutdown_ends_the_server_with_code_1() {
    let dir = project("default_packs = false\nterms = [\"t.csv\"]\n");
    let mut s = Server::start(dir.path());
    s.handshake();
    s.send(json!({"jsonrpc":"2.0","method":"exit"}));
    assert_eq!(s.exit_code(), Some(1));
}

fn replace(d: (u64, u64, u64)) -> (u64, u64, u64, String) {
    (d.0, d.1, d.2, "replace".to_string())
}

#[test]
fn a_change_replaces_the_checked_text() {
    let dir = project("default_packs = false\nterms = [\"t.csv\"]\n");
    let mut s = Server::start(dir.path());
    s.handshake();
    let uri = s.open(&dir.path().join("doc.md"), "확인");
    assert_eq!(s.next_diagnostics(), vec![]);
    s.send(
        json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
        "textDocument":{"uri":uri,"version":2},
        "contentChanges":[{"text":"확인 플릿"}]}}),
    );
    assert_eq!(s.next_diagnostics(), vec![replace((0, 3, 5))]);
}

#[test]
fn a_save_checks_again_with_the_current_lists() {
    let dir = project("default_packs = false\nterms = [\"t.csv\"]\n");
    let mut s = Server::start(dir.path());
    s.handshake();
    let uri = s.open(&dir.path().join("doc.md"), "플릿 확인");
    assert_eq!(s.next_diagnostics(), vec![replace((0, 0, 2))]);
    fs::write(
        dir.path().join("t.csv"),
        "term,regex,gloss,action\nBH-FDR,,,explain\n",
    )
    .unwrap();
    s.send(
        json!({"jsonrpc":"2.0","method":"textDocument/didSave","params":{
        "textDocument":{"uri":uri}}}),
    );
    assert_eq!(s.next_diagnostics(), vec![]);
}

#[test]
fn crlf_markdown_keeps_positions_on_the_right_lines() {
    let dir = project("default_packs = false\nterms = [\"t.csv\"]\n");
    let mut s = Server::start(dir.path());
    s.handshake();
    s.open(
        &dir.path().join("doc.md"),
        "확인\r\n확인 확인\r\n확인 플릿\r\n",
    );
    assert_eq!(s.next_diagnostics(), vec![replace((2, 3, 5))]);
}

#[test]
fn a_document_without_a_file_is_checked_with_the_default_packs() {
    let dir = default_pack_only();
    let mut s = Server::start(dir.path());
    s.handshake();
    s.open_uri("untitled:Untitled-1", "확인 플릿");
    assert_eq!(s.next_diagnostics(), vec![replace((0, 3, 5))]);
}

#[test]
fn require_project_skips_a_document_without_a_file() {
    let dir = default_pack_only();
    let mut s = Server::start(dir.path());
    s.handshake_with(Some(json!({"requireProject": true})));
    s.open_uri("untitled:Untitled-1", "확인 플릿");
    assert_eq!(s.next_diagnostics(), vec![]);
}

#[test]
fn require_project_values_other_than_true_leave_the_gate_off() {
    for value in [json!(false), json!("true"), json!(1)] {
        let dir = default_pack_only();
        let mut s = Server::start(dir.path());
        s.handshake_with(Some(json!({ "requireProject": value })));
        s.open(&dir.path().join("doc.md"), "확인 플릿");
        assert_eq!(
            s.next_diagnostics(),
            vec![replace((0, 3, 5))],
            "requireProject = {value}"
        );
    }
}

/// The server reading its lists from a fake GitLab packs project.
mod remote {
    use super::*;
    use crate::common::fake_gitlab::FakeGitlab;
    use crate::common::{format_date, now_epoch};

    const TOKEN: &str = "tok-SECRET-0123456789";
    const WRONG_TOKEN: &str = "tok-WRONG-9876543210";
    const HEAD1: &str = "1111111111111111111111111111111111111111";

    fn packs_repo() -> FakeGitlab {
        let fake = FakeGitlab::start("acme/lists");
        fake.require_token(TOKEN);
        fake.put_file("config.toml", b"default_packs = [\"packs/demo\"]\n");
        fake.put_file(
            "packs/demo/pack.toml",
            b"name = \"demo\"\nlists = [\"terms.csv\"]\n",
        );
        fake.put_file("packs/demo/terms.csv", CSV.as_bytes());
        fake.set_head(HEAD1);
        fake
    }

    /// A server in remote mode on an empty home; its stderr is captured.
    fn start(url: &str, cache: &Path, token: &str) -> (Server, TempDir) {
        let home = TempDir::new().unwrap();
        let mut command = Command::new(BIN);
        without_packs_vars(&mut command)
            .arg("lsp")
            .current_dir(home.path())
            .env("XDG_CONFIG_HOME", home.path().join(".config"))
            .env("XDG_STATE_HOME", home.path().join("state"))
            .env("HOME", home.path())
            .env("SILVERPLATE_PACKS_URL", url)
            .env("SILVERPLATE_PACKS_TOKEN", token)
            .env("SILVERPLATE_CACHE_DIR", cache)
            .stderr(Stdio::piped());
        let mut s = Server::spawn(command);
        s.handshake();
        (s, home)
    }

    fn edit(s: &mut Server, uri: &str, version: u32) {
        s.send(
            json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
            "textDocument":{"uri":uri,"version":version},
            "contentChanges":[{"text":"플릿 확인"}]}}),
        );
    }

    /// Shut down and return every frame up to the reply, with the stderr text.
    fn finish(mut s: Server) -> (Vec<Value>, String) {
        s.send(json!({"jsonrpc":"2.0","id":99,"method":"shutdown"}));
        let mut frames = Vec::new();
        loop {
            let f = s.next();
            let done = f["id"] == 99;
            frames.push(f);
            if done {
                break;
            }
        }
        let _ = s.child.kill();
        let _ = s.child.wait();
        let mut err = String::new();
        if let Some(mut e) = s.child.stderr.take() {
            let _ = e.read_to_string(&mut err);
        }
        (frames, err)
    }

    fn no_token(frames: &[Value], stderr: &str) {
        let all = format!("{frames:?}{stderr}");
        for secret in [TOKEN, WRONG_TOKEN] {
            assert!(!all.contains(secret), "token leaked: {all}");
        }
    }

    fn count(frames: &[Value], method: &str) -> usize {
        frames.iter().filter(|f| f["method"] == method).count()
    }

    #[test]
    fn many_edits_in_a_few_seconds_ask_gitlab_once() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let (mut s, home) = start(&fake.url(), cache.path(), TOKEN);
        let uri = s.open(&home.path().join("doc.md"), "플릿 확인");
        s.until_method("textDocument/publishDiagnostics");
        for v in 2..12 {
            edit(&mut s, &uri, v);
        }
        let (frames, err) = finish(s);
        assert_eq!(count(&frames, "textDocument/publishDiagnostics"), 10);
        no_token(&frames, &err);
        let asked = fake
            .requests()
            .iter()
            .filter(|(target, _)| target.contains("/repository/branches/main"))
            .count();
        assert_eq!(asked, 1, "{:?}", fake.requests());
    }

    #[test]
    fn an_unreachable_gitlab_logs_the_dated_warning_once() {
        let fake = packs_repo();
        let url = fake.url();
        let cache = TempDir::new().unwrap();
        let before = now_epoch();
        // A first session makes the copy.
        let (mut first, home) = start(&url, cache.path(), TOKEN);
        first.open(&home.path().join("doc.md"), "플릿 확인");
        first.until_method("textDocument/publishDiagnostics");
        finish(first);
        fake.stop();
        let (mut s, home) = start(&url, cache.path(), TOKEN);
        let uri = s.open(&home.path().join("doc.md"), "플릿 확인");
        for v in 2..4 {
            edit(&mut s, &uri, v);
        }
        let (frames, err) = finish(s);
        let mut dates = vec![format_date(before), format_date(now_epoch())];
        dates.dedup();
        let wanted: Vec<String> = dates
            .iter()
            .map(|d| format!("word lists from {d} (GitLab not reachable)"))
            .collect();
        let logs: Vec<&Value> = frames
            .iter()
            .filter(|f| f["method"] == "window/logMessage")
            .collect();
        assert_eq!(logs.len(), 1, "{frames:?}");
        let text = logs[0]["params"]["message"].as_str().unwrap();
        assert!(wanted.iter().any(|w| text.contains(w)), "{text}");
        assert_eq!(logs[0]["params"]["type"], 2);
        assert_eq!(count(&frames, "textDocument/publishDiagnostics"), 3);
        assert_eq!(count(&frames, "window/showMessage"), 0);
        no_token(&frames, &err);
    }

    #[test]
    fn a_refused_token_shows_an_error_once_per_distinct_text() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let (mut s, home) = start(&fake.url(), cache.path(), WRONG_TOKEN);
        let uri = s.open(&home.path().join("doc.md"), "플릿 확인");
        for v in 2..5 {
            edit(&mut s, &uri, v);
        }
        let (frames, err) = finish(s);
        let shown: Vec<&Value> = frames
            .iter()
            .filter(|f| f["method"] == "window/showMessage")
            .collect();
        assert_eq!(shown.len(), 1, "{frames:?}");
        assert_eq!(shown[0]["params"]["type"], 1);
        assert_eq!(count(&frames, "textDocument/publishDiagnostics"), 0);
        no_token(&frames, &err);
        // The refusal is replayed for a few seconds, not asked on every keystroke.
        let heads = fake
            .requests()
            .iter()
            .filter(|(line, _)| line.contains("/repository/branches/main"))
            .count();
        assert_eq!(heads, 1);
    }
}

fn change(s: &mut Server, uri: &str, version: u32, text: &str) {
    s.send(
        json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
        "textDocument":{"uri":uri,"version":version},
        "contentChanges":[{"text":text}]}}),
    );
}

fn save(s: &mut Server, uri: &str) {
    s.send(
        json!({"jsonrpc":"2.0","method":"textDocument/didSave","params":{
        "textDocument":{"uri":uri}}}),
    );
}

/// The lines of the record the server under `dir` keeps.
fn record_lines(dir: &Path) -> Vec<Value> {
    fs::read_to_string(common::at(dir, "state/silverplate/record.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn lsp_records_on_open_and_save_not_on_change() {
    let dir = project("default_packs = false\nterms = [\"t.csv\"]\n");
    // A user list too, so a document with no file (which has no project) is checked.
    let cfg = common::at(dir.path(), "xdg/silverplate");
    fs::create_dir_all(common::at(&cfg, "packs/demo")).unwrap();
    fs::write(cfg.join("config.toml"), "default_packs = [\"packs/demo\"]\n").unwrap();
    fs::write(
        common::at(&cfg, "packs/demo/pack.toml"),
        "name = \"demo\"\nlists = [\"t.csv\"]\n",
    )
    .unwrap();
    fs::write(common::at(&cfg, "packs/demo/t.csv"), CSV).unwrap();
    let path = dir.path().join("doc.md");
    fs::write(&path, "플릿 확인").unwrap();
    let mut s = Server::start(dir.path());
    s.handshake();
    let uri = s.open(&path, "플릿 확인");
    assert_eq!(s.next_diagnostics(), vec![replace((0, 0, 2))]);
    for (v, text) in [(2, "플릿 확인 가"), (3, "플릿 확인 가나"), (4, "플릿 확인 가나다")] {
        change(&mut s, &uri, v, text);
        s.next_diagnostics();
    }
    // Opening wrote one line; the three changes wrote none.
    let lines = record_lines(dir.path());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["via"], "lsp");
    assert!(lines[0]["doc"].is_string());
    // A save after a change that removes the finding writes the second line.
    change(&mut s, &uri, 5, "확인");
    assert_eq!(s.next_diagnostics(), vec![]);
    save(&mut s, &uri);
    assert_eq!(s.next_diagnostics(), vec![]);
    let lines = record_lines(dir.path());
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[1]["via"], "lsp");
    assert_eq!(lines[1]["doc"], lines[0]["doc"]);
    // A save with no change writes nothing.
    save(&mut s, &uri);
    assert_eq!(s.next_diagnostics(), vec![]);
    assert_eq!(record_lines(dir.path()).len(), 2);
    // A buffer with no file is not recorded.
    s.open_uri("untitled:Untitled-1", "플릿");
    assert_eq!(s.next_diagnostics(), vec![replace((0, 0, 2))]);
    assert_eq!(record_lines(dir.path()).len(), 2);
}

#[test]
fn editor_checks_never_record_a_model() {
    let dir = project("default_packs = false\nterms = [\"t.csv\"]\n");
    let path = dir.path().join("doc.md");
    fs::write(&path, "플릿 확인").unwrap();
    let mut command = Command::new(BIN);
    without_packs_vars(&mut command)
        .arg("lsp")
        .current_dir(dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join("xdg"))
        .env("XDG_STATE_HOME", dir.path().join("state"))
        .env("HOME", dir.path())
        .env_remove("SILVERPLATE_RECORD")
        .env("SILVERPLATE_MODEL", "m-env")
        .stderr(Stdio::null());
    let mut s = Server::spawn(command);
    s.handshake();
    s.open(&path, "플릿 확인");
    assert_eq!(s.next_diagnostics(), vec![replace((0, 0, 2))]);
    let lines = record_lines(dir.path());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].get("model").is_none(), "{lines:?}");
    assert!(lines[0]["chars"].is_u64(), "{lines:?}");
}

#[cfg(unix)]
/// A server started from a temp copy of the program, so the test can replace the file.
fn start_copy(program: &common::TempProgram, dir: &Path) -> Server {
    let mut command = Command::new(program.path());
    without_packs_vars(&mut command)
        .arg("lsp")
        .current_dir(dir)
        .env("XDG_CONFIG_HOME", dir.join("xdg"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("HOME", dir)
        .env_remove("SILVERPLATE_RECORD")
        .env_remove("SILVERPLATE_MODEL")
        .stderr(Stdio::null());
    Server::spawn(command)
}

const UPDATED: &str =
    "silverplate was updated; restart silverplate in your editor to use the new version.";

#[cfg(unix)]
#[test]
fn a_replaced_program_is_announced_once() {
    let dir = default_pack_only();
    let program = common::TempProgram::new(BIN);
    let mut s = start_copy(&program, dir.path());
    s.handshake();
    program.replace_with_copy();
    let path = dir.path().join("a.md");
    fs::write(&path, "hello").unwrap();
    s.open(&path, "hello");
    let (_, shown) = s.until_method("window/showMessage");
    assert_eq!(shown["params"]["type"], 3, "{shown}");
    assert_eq!(shown["params"]["message"], UPDATED, "{shown}");
    // The old program keeps serving.
    s.next_diagnostics();
    program.replace_with_copy();
    s.open(&path, "hello again");
    let (before, _) = s.until_method("textDocument/publishDiagnostics");
    assert!(
        before.iter().all(|f| f["method"] != "window/showMessage"),
        "{before:?}"
    );
}

#[cfg(unix)]
#[test]
fn an_unchanged_program_says_nothing() {
    let dir = default_pack_only();
    let program = common::TempProgram::new(BIN);
    let mut s = start_copy(&program, dir.path());
    s.handshake();
    let path = dir.path().join("a.md");
    fs::write(&path, "hello").unwrap();
    for _ in 0..2 {
        s.open(&path, "hello");
        let (before, _) = s.until_method("textDocument/publishDiagnostics");
        assert!(
            before.iter().all(|f| f["method"] != "window/showMessage"),
            "{before:?}"
        );
    }
}

#[test]
fn lsp_with_a_lists_folder_uses_its_rows() {
    let dir = TempDir::new().unwrap();
    let lists = common::at(dir.path(), "ext/lists");
    fs::create_dir_all(common::at(&lists, "packs/demo")).unwrap();
    fs::write(lists.join("config.toml"), "default_packs = [\"packs/demo\"]\n").unwrap();
    fs::write(common::at(&lists, "packs/demo/pack.toml"), "name = \"demo\"\nlists = [\"t.csv\"]\n").unwrap();
    fs::write(common::at(&lists, "packs/demo/t.csv"), CSV).unwrap();
    let mut command = Command::new(BIN);
    without_packs_vars(&mut command)
        .arg("lsp")
        .arg("--lists-dir")
        .arg(&lists)
        .current_dir(dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join("xdg"))
        .env("XDG_STATE_HOME", dir.path().join("state"))
        .env("HOME", dir.path())
        .env("SILVERPLATE_RECORD", "0")
        .stderr(Stdio::null());
    let mut s = Server::spawn(command);
    s.handshake();
    s.open(&dir.path().join("draft.md"), "플릿 점검을 마쳤다.");
    let found = s.next_diagnostics();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].3, "replace");
}

#[test]
fn lsp_with_an_incomplete_lists_folder_exits_before_listening() {
    let dir = TempDir::new().unwrap();
    let mut command = Command::new(BIN);
    without_packs_vars(&mut command)
        .arg("lsp")
        .arg("--lists-dir")
        .arg(dir.path().join("nothing-here"))
        .env("XDG_CONFIG_HOME", dir.path().join("xdg"))
        .env("HOME", dir.path())
        .stderr(Stdio::null());
    let mut s = Server::spawn(command);
    assert_eq!(s.exit_code(), Some(1));
}
