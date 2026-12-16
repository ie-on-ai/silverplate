//! `silverplate serve`: the hosted checker over MCP's Streamable HTTP.
#![cfg(feature = "hosted")]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_silverplate");
const REPO: &str = env!("CARGO_MANIFEST_DIR");

/// The listening line's start; the address and port follow.
const LISTENING: &str = "silverplate serve: listening on ";

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// No `SILVERPLATE_*` variable from the shell running the tests, and folders of the test's own.
fn isolated(c: &mut Command, home: &Path) {
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("SILVERPLATE_") {
            c.env_remove(key);
        }
    }
    c.env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("xdg"))
        .env("XDG_STATE_HOME", home.join("state"));
}

/// A child's output lines, collected as they come.
type Lines = Arc<Mutex<Vec<String>>>;

struct Serve {
    child: Child,
    port: u16,
    stdout: Lines,
    stderr: Lines,
    readers: Vec<JoinHandle<()>>,
}

impl Drop for Serve {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Serve {
    /// The counts lines on standard output so far.
    fn counts(&self) -> Vec<Value> {
        counts_lines(&self.stdout.lock().unwrap())
    }

    /// Sends SIGTERM and waits up to 10 seconds for the exit: the status, then every line of
    /// standard output and standard error.
    #[cfg(unix)]
    fn terminate(&mut self) -> (std::process::ExitStatus, Vec<String>, Vec<String>) {
        self.send_term();
        self.wait_for_exit()
    }

    #[cfg(unix)]
    fn send_term(&self) {
        let sent = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status()
            .unwrap();
        assert!(sent.success());
    }

    /// Waits up to 10 seconds for the exit: the status, then every line of standard output and
    /// standard error.
    #[cfg(unix)]
    fn wait_for_exit(&mut self) -> (std::process::ExitStatus, Vec<String>, Vec<String>) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "no exit within 10 seconds");
            thread::sleep(Duration::from_millis(50));
        };
        for reader in self.readers.drain(..) {
            reader.join().unwrap();
        }
        let stdout = self.stdout.lock().unwrap().clone();
        let stderr = self.stderr.lock().unwrap().clone();
        (status, stdout, stderr)
    }
}

/// Reads `from` line by line into `into` until it closes, sending the first line on `first`.
fn collect(
    from: impl Read + Send + 'static,
    into: Lines,
    mut first: Option<mpsc::Sender<String>>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        // Bytes, not text: output that is not UTF-8 must not stop the reading.
        for line in BufReader::new(from).split(b'\n') {
            let Ok(line) = line else { break };
            let line = String::from_utf8_lossy(&line).into_owned();
            if let Some(first) = first.take() {
                let _ = first.send(line.clone());
            }
            into.lock().unwrap().push(line);
        }
    })
}

/// Starts `serve` on a free port with a copy of `examples/config`, plus `extra` arguments;
/// `--counts-every 1` unless `extra` gives it.
fn start(extra: &[&str]) -> (Serve, TempDir) {
    start_with_env(extra, &[])
}

/// As `start`, with `env` set for the server.
fn start_with_env(extra: &[&str], env: &[(&str, &str)]) -> (Serve, TempDir) {
    let home = TempDir::new().unwrap();
    let config = home.path().join("config");
    copy_dir(&Path::new(REPO).join("examples/config"), &config);
    let mut command = Command::new(BIN);
    isolated(&mut command, home.path());
    for (key, value) in env {
        command.env(key, value);
    }
    command
        .arg("serve")
        .arg("--config")
        .arg(&config)
        .args(["--port", "0"]);
    if !extra.contains(&"--counts-every") {
        command.args(["--counts-every", "1"]);
    }
    let mut child = command
        .args(extra)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = Lines::default();
    let stderr = Lines::default();
    let (tx, rx) = mpsc::channel();
    // Both pipes are read to the end, so the server never writes to a closed or full pipe.
    let readers = vec![
        collect(child.stdout.take().unwrap(), Arc::clone(&stdout), Some(tx)),
        collect(child.stderr.take().unwrap(), Arc::clone(&stderr), None),
    ];
    // Built before the wait, so the child is killed if the line never comes.
    let mut serve = Serve {
        child,
        port: 0,
        stdout,
        stderr,
        readers,
    };
    let line = rx.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|_| {
        panic!(
            "no listening line within 10 seconds; stderr: {:?}",
            serve.stderr.lock().unwrap()
        )
    });
    serve.port = line
        .strip_prefix(LISTENING)
        .and_then(|addr| addr.rsplit(':').next())
        .and_then(|port| port.parse().ok())
        .unwrap_or_else(|| panic!("not a listening line: {line:?}"));
    (serve, home)
}

/// One HTTP/1.1 exchange with `Connection: close`: the status, the headers (names lowercased)
/// and the body.
fn http(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> (u16, Vec<(String, String)>, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    let mut bytes = request.into_bytes();
    bytes.extend_from_slice(body);
    // A server may answer before it has read a body it refuses; the answer is still read below.
    let _ = stream.write_all(&bytes);
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    let response = String::from_utf8(response).unwrap();
    let (head, body) = response
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("no end of headers in {response:?}"));
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("no status line in {head:?}"));
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    (status, headers, body.to_string())
}

/// A POST of `body` to `path` that does not read the answer as HTTP: the bytes that came back,
/// none when the server closed the connection without an answer.
#[cfg(unix)]
fn post_raw(port: u16, path: &str, body: &str) -> Vec<u8> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response);
    response
}

/// Waits up to 5 seconds for the server on `port` to stop taking connections, as it does once
/// a stop has begun.
#[cfg(unix)]
fn wait_until_refused(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while TcpStream::connect(("127.0.0.1", port)).is_ok() {
        assert!(Instant::now() < deadline, "still taking connections after 5 seconds");
        thread::sleep(Duration::from_millis(20));
    }
}

/// A POST with the headers an MCP client sends.
fn post(port: u16, path: &str, body: &str) -> (u16, Vec<(String, String)>, String) {
    http(
        port,
        "POST",
        path,
        &[
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
        ],
        body.as_bytes(),
    )
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

fn init() -> String {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"},
        },
    })
    .to_string()
}

fn check_text(text: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {"name": "check_text", "arguments": {"text": text, "format": "md"}},
    })
    .to_string()
}

/// `check_text` of `text` as English, so the check reads the English example pack's list.
#[cfg(unix)]
fn check_english(text: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "check_text",
            "arguments": {"text": text, "format": "md", "language": "en"},
        },
    })
    .to_string()
}

/// The English example pack's list in the config of a server `start` gave `home`.
#[cfg(unix)]
fn english_list(home: &TempDir) -> std::path::PathBuf {
    home.path().join("config/packs/example-en/terms.csv")
}

/// Puts a named pipe in place of `file` and returns what the file held. The server reads its
/// lists on every check, so a check that reads `file` now waits in that read until `held` has
/// opened the pipe and the bytes are written and the pipe closed: a test can keep one check in
/// progress for as long as it needs, with no race against the clock.
#[cfg(unix)]
fn pipe_in_place_of(file: &Path) -> Vec<u8> {
    let rows = fs::read(file).unwrap();
    fs::remove_file(file).unwrap();
    let made = Command::new("mkfifo").arg(file).status().unwrap();
    assert!(made.success(), "mkfifo failed");
    rows
}

/// The write end of the pipe at `pipe`, once a check has opened it to read: from then on that
/// check is in progress, waiting for the bytes. Waits up to 10 seconds for the check.
#[cfg(unix)]
fn held(pipe: &Path) -> fs::File {
    let (tx, rx) = mpsc::channel();
    let pipe = pipe.to_path_buf();
    // Opening a pipe to write waits until something opens it to read.
    thread::spawn(move || {
        let _ = tx.send(fs::OpenOptions::new().write(true).open(pipe));
    });
    rx.recv_timeout(Duration::from_secs(10))
        .expect("no check read the list within 10 seconds")
        .unwrap()
}

fn writing_guide() -> String {
    json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {"name": "writing_guide", "arguments": {"language": "en"}},
    })
    .to_string()
}

/// The lines of `stdout` that are counts lines.
fn counts_lines(stdout: &[String]) -> Vec<Value> {
    stdout
        .iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line.get("counts").is_some())
        .collect()
}

/// The last counts line that `wanted` accepts, waiting up to 5 seconds for one.
fn wait_for_counts(serve: &Serve, wanted: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(line) = serve.counts().into_iter().rev().find(|line| wanted(line)) {
            return line;
        }
        assert!(
            Instant::now() < deadline,
            "no such counts line within 5 seconds: {:?}",
            serve.stdout.lock().unwrap()
        );
        thread::sleep(Duration::from_millis(50));
    }
}

/// Whether `day` is written `YYYY-MM-DD`.
fn is_day(day: &Value) -> bool {
    let day = day.as_str().unwrap_or_default();
    day.len() == 10
        && day.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        })
}

/// Whether `since` is a time in Korea to the second, `YYYY-MM-DDTHH:MM:SS+09:00`.
fn is_since(since: &Value) -> bool {
    let since = since.as_str().unwrap_or_default();
    since.len() == 25
        && since.ends_with("+09:00")
        && since.bytes().take(19).enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            10 => b == b'T',
            13 | 16 => b == b':',
            _ => b.is_ascii_digit(),
        })
}

/// `(where, kind, term, gloss)` of each finding.
fn findings(list: &Value) -> Vec<(Value, Value, Value, Value)> {
    list.as_array()
        .unwrap_or_else(|| panic!("not a list of findings: {list}"))
        .iter()
        .map(|f| {
            (
                f["where"].clone(),
                f["kind"].clone(),
                f["term"].clone(),
                f["gloss"].clone(),
            )
        })
        .collect()
}

/// The findings of `check_text` on the server for the text of `draft`.
fn served_findings(port: u16, draft: &str) -> Vec<(Value, Value, Value, Value)> {
    let text = fs::read_to_string(Path::new(REPO).join(draft)).unwrap();
    let (status, _, body) = post(port, "/mcp", &check_text(&text));
    assert_eq!(status, 200, "{body}");
    let reply: Value = serde_json::from_str(&body).unwrap();
    assert!(reply["result"].get("isError").is_none(), "{reply}");
    findings(&reply["result"]["structuredContent"]["findings"])
}

#[test]
fn initialize_answers_with_json() {
    let (serve, _home) = start(&[]);
    let (status, headers, body) = post(serve.port, "/mcp", &init());
    assert_eq!(status, 200, "{body}");
    let content_type = header(&headers, "content-type").unwrap_or_default();
    assert!(content_type.starts_with("application/json"), "{content_type}");
    let reply: Value = serde_json::from_str(&body).unwrap();
    let instructions = reply["result"]["instructions"].as_str().unwrap();
    assert!(
        instructions.contains("This server keeps no text"),
        "{instructions}"
    );
}

#[test]
fn notification_gets_202() {
    let (serve, _home) = start(&[]);
    let (status, _, body) = post(
        serve.port,
        "/mcp",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    );
    assert_eq!(status, 202);
    assert_eq!(body, "");
}

#[test]
fn get_and_delete_are_405() {
    let (serve, _home) = start(&[]);
    let (status, _, _) = http(serve.port, "GET", "/mcp", &[], b"");
    assert_eq!(status, 405);
    let (status, _, _) = http(serve.port, "DELETE", "/mcp/chatgpt", &[], b"");
    assert_eq!(status, 405);
}

#[test]
fn listing_paths_and_health() {
    let (serve, _home) = start(&[]);
    let (status, _, body) = post(serve.port, "/mcp/chatgpt", &init());
    assert_eq!(status, 200, "{body}");
    let (status, _, _) = post(serve.port, "/mcp/nope", &init());
    assert_eq!(status, 404);
    let (status, _, body) = http(serve.port, "GET", "/healthz", &[], b"");
    assert_eq!(status, 200);
    assert_eq!(body, "ok");
}

#[test]
fn protocol_version_header() {
    let (serve, _home) = start(&[]);
    let with_version = |version: &str| {
        http(
            serve.port,
            "POST",
            "/mcp",
            &[
                ("Content-Type", "application/json"),
                ("MCP-Protocol-Version", version),
            ],
            init().as_bytes(),
        )
    };
    let (status, _, body) = with_version("1999-01-01");
    assert_eq!(status, 400);
    assert_eq!(body, "unsupported MCP-Protocol-Version");
    let (status, _, body) = with_version("2025-06-18");
    assert_eq!(status, 200, "{body}");
    let (status, _, body) = post(serve.port, "/mcp", &init());
    assert_eq!(status, 200, "{body}");
}

#[test]
fn lenient_about_accept_and_session_headers() {
    let (serve, _home) = start(&[]);
    let (status, headers, body) = http(
        serve.port,
        "POST",
        "/mcp",
        &[("Content-Type", "application/json"), ("Mcp-Session-Id", "abc")],
        init().as_bytes(),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(header(&headers, "mcp-session-id"), None);
}

#[test]
fn batch_and_garbage_get_400_with_rpc_error() {
    let (serve, _home) = start(&[]);
    for (body, code) in [(format!("[{}]", init()), -32600), ("not json".to_string(), -32700)] {
        let (status, _, answer) = post(serve.port, "/mcp", &body);
        assert_eq!(status, 400, "{answer}");
        let reply: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(reply["error"]["code"], code, "{reply}");
        assert_eq!(reply["id"], Value::Null, "{reply}");
    }
    let (status, _, answer) = http(serve.port, "POST", "/mcp", &[], b"{\"id\": \xff}");
    assert_eq!(status, 400, "{answer}");
    let reply: Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(reply["error"]["code"], -32700, "{reply}");
}

#[test]
fn oversized_body_is_413() {
    let (serve, _home) = start(&[]);
    let body = vec![b' '; 1_048_577];
    let (status, _, _) = http(serve.port, "POST", "/mcp", &[], &body);
    assert_eq!(status, 413);
    // A body of exactly 1 MiB is read: spaces around a request.
    let request = init();
    let mut body = vec![b' '; 1_048_576 - request.len()];
    body.extend_from_slice(request.as_bytes());
    let (status, _, answer) = http(serve.port, "POST", "/mcp", &[], &body);
    assert_eq!(status, 200, "{answer}");
}

#[test]
fn path_limit_gives_429_with_retry_after() {
    let (serve, _home) = start(&["--path-limit", "2"]);
    for _ in 0..2 {
        let (status, _, body) = post(serve.port, "/mcp/chatgpt", &init());
        assert_eq!(status, 200, "{body}");
    }
    let (status, headers, _) = post(serve.port, "/mcp/chatgpt", &init());
    assert_eq!(status, 429);
    assert_eq!(header(&headers, "retry-after"), Some("60"));
    let (status, _, body) = post(serve.port, "/mcp/claude", &init());
    assert_eq!(status, 200, "{body}");
}

#[test]
fn total_limit_counts_every_path() {
    let (serve, _home) = start(&["--total-limit", "3"]);
    for path in ["/mcp", "/mcp/chatgpt", "/mcp/claude"] {
        let (status, _, body) = post(serve.port, path, &init());
        assert_eq!(status, 200, "{path}: {body}");
    }
    let (status, headers, _) = post(serve.port, "/mcp/playmcp", &init());
    assert_eq!(status, 429);
    assert_eq!(header(&headers, "retry-after"), Some("60"));
}

#[test]
fn check_text_matches_the_cli() {
    let (serve, _home) = start(&[]);
    for draft in ["examples/draft-en.md", "examples/draft-ko.md"] {
        let home = TempDir::new().unwrap();
        copy_dir(
            &Path::new(REPO).join("examples/config"),
            &home.path().join("xdg/silverplate"),
        );
        let mut command = Command::new(BIN);
        isolated(&mut command, home.path());
        let out = command
            .args(["check", "--json", draft])
            .current_dir(REPO)
            .env("SILVERPLATE_RECORD", "0")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{draft}");
        let cli: Value = serde_json::from_slice(&out.stdout).unwrap();
        let cli = findings(&cli);
        assert!(!cli.is_empty(), "{draft}");
        assert_eq!(served_findings(serve.port, draft), cli, "{draft}");
    }
}

#[test]
fn serve_ignores_packs_repo_variables() {
    let (plain, _plain_home) = start(&[]);
    let (with_packs, _packs_home) = start_with_env(
        &[],
        &[
            ("SILVERPLATE_PACKS_URL", "https://packs.invalid/x.git"),
            ("SILVERPLATE_PACKS_TOKEN", "t"),
        ],
    );
    let want = served_findings(plain.port, "examples/draft-en.md");
    assert!(!want.is_empty());
    assert_eq!(served_findings(with_packs.port, "examples/draft-en.md"), want);
}

/// Runs `serve --config <config> --port 0` with `args` and waits up to 10 seconds for it to
/// exit; one still serving then is killed and fails the test. The status, standard output and
/// standard error.
fn serve_to_exit(
    home: &Path,
    config: &Path,
    args: &[&str],
) -> (std::process::ExitStatus, String, String) {
    let mut command = Command::new(BIN);
    isolated(&mut command, home);
    let mut child = command
        .arg("serve")
        .arg("--config")
        .arg(config)
        .args(["--port", "0"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("serve {args:?}: still serving after 10 seconds");
        }
        thread::sleep(Duration::from_millis(50));
    };
    let mut stdout = String::new();
    child.stdout.take().unwrap().read_to_string(&mut stdout).unwrap();
    let mut stderr = String::new();
    child.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    (status, stdout, stderr)
}

#[test]
fn counts_every_out_of_range_is_refused() {
    let home = TempDir::new().unwrap();
    let config = Path::new(REPO).join("examples/config");
    for seconds in ["0", "86401"] {
        let (status, _, stderr) =
            serve_to_exit(home.path(), &config, &["--counts-every", seconds]);
        assert_eq!(status.code(), Some(2), "{seconds}: {stderr}");
        assert!(stderr.contains("--counts-every"), "{seconds}: {stderr}");
    }
}

/// Starts `serve` on a copy of `examples/config` with `adds` appended to the file `file` in it:
/// it must exit 1 before it listens, with one line on standard error ending in `reason`.
fn does_not_start(file: &str, adds: &str, reason: &str) {
    let home = TempDir::new().unwrap();
    let config = home.path().join("config");
    copy_dir(&Path::new(REPO).join("examples/config"), &config);
    let path = config.join(file);
    let mut text = fs::read_to_string(&path).unwrap();
    text.push_str(adds);
    fs::write(path, text).unwrap();
    let (status, stdout, stderr) = serve_to_exit(home.path(), &config, &[]);
    assert_eq!(status.code(), Some(1), "{file}: {stderr}");
    assert_eq!(stdout, "", "{file}: no listening line");
    let start = format!(
        "silverplate serve: the config at {} does not load: ",
        config.display()
    );
    assert!(stderr.starts_with(&start), "{file}: {stderr}");
    assert!(stderr.trim_end().ends_with(reason), "{file}: {stderr}");
    assert_eq!(stderr.lines().count(), 1, "{file}: {stderr}");
}

#[test]
fn a_config_that_does_not_load_stops_the_start() {
    // A pack chosen by name that is not there: an error.
    does_not_start(
        "config.toml",
        "named_packs = [\"packs/missing\"]\n",
        // The folder is printed as this system writes it.
        &"packs/missing: pack folder not found".replace('/', std::path::MAIN_SEPARATOR_STR),
    );
    // A key that loading warns about.
    does_not_start(
        "packs/example-en/pack.toml",
        "colour = \"red\"\n",
        "pack.toml: unknown key `colour` ignored",
    );
}

#[test]
fn counts_line_per_path() {
    let (serve, _home) = start(&[]);
    let draft = fs::read_to_string(Path::new(REPO).join("examples/draft-en.md")).unwrap();
    for _ in 0..2 {
        let (status, _, body) = post(serve.port, "/mcp/chatgpt", &check_text(&draft));
        assert_eq!(status, 200, "{body}");
    }
    let (status, _, body) = post(serve.port, "/mcp", &writing_guide());
    assert_eq!(status, 200, "{body}");
    let reply: Value = serde_json::from_str(&body).unwrap();
    assert!(reply["result"].get("isError").is_none(), "{reply}");

    let chatgpt = wait_for_counts(&serve, |line| {
        line["path"] == "chatgpt" && line["checks"] == 2
    });
    assert!(is_day(&chatgpt["counts"]), "{chatgpt}");
    assert!(is_since(&chatgpt["since"]), "{chatgpt}");
    assert_eq!(
        chatgpt,
        json!({
            "counts": chatgpt["counts"],
            "path": "chatgpt",
            "since": chatgpt["since"],
            "checks": 2,
            "guides": 0,
            "prompts": 0,
            "refused": 0,
            "findings": {
                "unexplained: MTBF": 2,
                "replace: deep dive": 2,
                "replace: bandwidth": 2,
                "replace: touch base": 2,
            },
        })
    );
    let direct = wait_for_counts(&serve, |line| line["path"] == "direct");
    assert!(is_day(&direct["counts"]), "{direct}");
    assert_eq!(
        direct,
        json!({
            "counts": direct["counts"],
            "path": "direct",
            "since": chatgpt["since"],
            "checks": 0,
            "guides": 1,
            "prompts": 0,
            "refused": 0,
            "findings": {},
        })
    );
    // One run, one start: every line of it carries the same `since`.
    for line in serve.counts() {
        assert_eq!(line["since"], chatgpt["since"], "{line}");
    }
}

#[cfg(unix)]
#[test]
fn busy_gives_503_with_retry_after_and_counts_it() {
    let (serve, home) = start(&["--max-busy", "1"]);
    let list = english_list(&home);
    let rows = pipe_in_place_of(&list);
    let port = serve.port;
    let first = thread::spawn(move || post(port, "/mcp", &check_english("We need a deep dive.")));
    // The first check is now in its read of the list, holding the only place.
    let mut pipe = held(&list);
    let (status, headers, body) = post(port, "/mcp", &check_english("A deep dive."));
    assert_eq!(status, 503, "{body}");
    assert_eq!(header(&headers, "retry-after"), Some("1"));
    assert_eq!(body, "busy: try again in a second");
    pipe.write_all(&rows).unwrap();
    drop(pipe);
    let (status, _, body) = first.join().unwrap();
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("deep dive"), "{body}");
    let direct = wait_for_counts(&serve, |line| {
        line["path"] == "direct" && line["checks"] == 1
    });
    assert_eq!(direct["refused"], 1, "{direct}");
}

#[test]
fn max_busy_out_of_range_is_refused() {
    let home = TempDir::new().unwrap();
    let config = Path::new(REPO).join("examples/config");
    for busy in ["0", "257"] {
        let (status, stdout, stderr) = serve_to_exit(home.path(), &config, &["--max-busy", busy]);
        assert_eq!(status.code(), Some(2), "{busy}: {stderr}");
        assert!(stderr.contains("--max-busy"), "{busy}: {stderr}");
        assert_eq!(stdout, "", "{busy}");
    }
}

#[cfg(unix)]
#[test]
fn refused_counts_a_429_and_nothing_else() {
    let (mut serve, _home) = start(&["--path-limit", "3", "--counts-every", "3600"]);
    let (status, _, body) = post(serve.port, "/mcp/chatgpt", &init());
    assert_eq!(status, 200, "{body}");
    // A 400 (it uses a place in the minute) and a 413 (refused before the limits) are not
    // refusals.
    let (status, _, _) = http(
        serve.port,
        "POST",
        "/mcp/chatgpt",
        &[("MCP-Protocol-Version", "1999-01-01")],
        init().as_bytes(),
    );
    assert_eq!(status, 400);
    let (status, _, _) = http(serve.port, "POST", "/mcp/chatgpt", &[], &vec![b' '; 1_048_577]);
    assert_eq!(status, 413);
    let (status, _, body) = post(serve.port, "/mcp/chatgpt", &init());
    assert_eq!(status, 200, "{body}");
    let (status, _, _) = post(serve.port, "/mcp/chatgpt", &init());
    assert_eq!(status, 429);

    let (status, stdout, stderr) = serve.terminate();
    assert_eq!(status.code(), Some(0), "{stderr:?}");
    let counts = counts_lines(&stdout);
    // A refused request gives its path a line, though nothing on it was counted otherwise.
    let chatgpt = counts
        .iter()
        .rev()
        .find(|line| line["path"] == "chatgpt")
        .unwrap_or_else(|| panic!("no counts line for chatgpt: {stdout:?}"));
    assert!(is_since(&chatgpt["since"]), "{chatgpt}");
    assert_eq!(
        *chatgpt,
        json!({
            "counts": chatgpt["counts"],
            "path": "chatgpt",
            "since": chatgpt["since"],
            "checks": 0,
            "guides": 0,
            "prompts": 0,
            "refused": 1,
            "findings": {},
        })
    );
    assert_eq!(counts.len(), 1, "{stdout:?}");
}

#[cfg(unix)]
#[test]
fn sigterm_prints_the_counts() {
    let (mut serve, _home) = start(&["--counts-every", "3600"]);
    let (status, _, body) = post(serve.port, "/mcp", &check_text("a deep dive"));
    assert_eq!(status, 200, "{body}");
    let (status, stdout, stderr) = serve.terminate();
    assert_eq!(status.code(), Some(0), "{stderr:?}");
    let counts = counts_lines(&stdout);
    assert!(
        counts
            .iter()
            .any(|line| line["path"] == "direct" && line["checks"] == 1),
        "{stdout:?}"
    );
}

#[cfg(unix)]
#[test]
fn sigterm_lets_a_request_in_progress_finish_and_counts_it() {
    let (mut serve, home) = start(&["--counts-every", "3600"]);
    let list = english_list(&home);
    let rows = pipe_in_place_of(&list);
    let port = serve.port;
    let first = thread::spawn(move || post(port, "/mcp", &check_english("We need a deep dive.")));
    let mut pipe = held(&list);
    serve.send_term();
    // The stop has begun, and the check is still in progress.
    wait_until_refused(port);
    // A server that has already exited has closed its end, and the bytes go nowhere.
    let _ = pipe.write_all(&rows);
    drop(pipe);
    let (status, _, body) = first.join().unwrap();
    assert_eq!(status, 200, "{body}");
    let (status, stdout, stderr) = serve.wait_for_exit();
    assert_eq!(status.code(), Some(0), "{stderr:?}");
    let direct = counts_lines(&stdout)
        .into_iter()
        .rev()
        .find(|line| line["path"] == "direct")
        .unwrap_or_else(|| panic!("no counts line for direct: {stdout:?}"));
    assert_eq!(direct["checks"], 1, "{direct}");
    assert_eq!(direct["findings"], json!({"replace: deep dive": 1}), "{direct}");
}

#[cfg(unix)]
#[test]
fn sigterm_waits_at_most_5_seconds() {
    let (mut serve, home) = start(&["--counts-every", "3600"]);
    let port = serve.port;
    let (status, _, body) = post(port, "/mcp", &check_english("A deep dive."));
    assert_eq!(status, 200, "{body}");
    let list = english_list(&home);
    pipe_in_place_of(&list);
    let stuck = thread::spawn(move || post_raw(port, "/mcp", &check_english("We need a deep dive.")));
    let pipe = held(&list);
    let stopped = Instant::now();
    serve.send_term();
    let (status, stdout, stderr) = serve.wait_for_exit();
    let waited = stopped.elapsed();
    assert_eq!(status.code(), Some(0), "{stderr:?}");
    assert!(waited >= Duration::from_millis(4900), "{waited:?}");
    assert!(waited < Duration::from_secs(9), "{waited:?}");
    // The check that never finished got no answer and is not counted; the one before it is.
    assert_eq!(stuck.join().unwrap(), b"");
    drop(pipe);
    let direct = counts_lines(&stdout)
        .into_iter()
        .rev()
        .find(|line| line["path"] == "direct")
        .unwrap_or_else(|| panic!("no counts line for direct: {stdout:?}"));
    assert_eq!(direct["checks"], 1, "{direct}");
}

#[cfg(unix)]
#[test]
fn no_draft_text_in_any_output() {
    const MARK: &str = "ZQXJ7731";
    let (mut serve, _home) = start(&[]);
    let port = serve.port;
    // A draft holding the mark, sent with the mark in a header too.
    let (status, _, body) = http(
        port,
        "POST",
        "/mcp/chatgpt",
        &[("Content-Type", "application/json"), ("Mcp-Session-Id", MARK)],
        check_text(&format!("{MARK} deep dive")).as_bytes(),
    );
    assert_eq!(status, 200, "{body}");
    // A body that is not JSON.
    let (status, _, _) = post(port, "/mcp", &format!("{{\"text\": \"{MARK}"));
    assert_eq!(status, 400);
    // A body one byte over the limit.
    let mut big = MARK.as_bytes().to_vec();
    big.resize(1_048_577, b' ');
    let (status, _, _) = http(port, "POST", "/mcp", &[], &big);
    assert_eq!(status, 413);
    // An unknown argument: a tool error, which is not counted.
    let mut unknown: Value = serde_json::from_str(&check_text("a deep dive")).unwrap();
    unknown["params"]["arguments"][MARK] = json!(MARK);
    let (status, _, body) = post(port, "/mcp/chatgpt", &unknown.to_string());
    assert_eq!(status, 200, "{body}");
    let reply: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    // A query string, and a listing path that does not exist.
    let (status, _, _) = http(port, "GET", &format!("/mcp?q={MARK}"), &[], b"");
    assert_eq!(status, 405);
    let (status, _, _) = post(port, &format!("/mcp/{MARK}"), &init());
    assert_eq!(status, 404);

    let (status, stdout, stderr) = serve.terminate();
    assert_eq!(status.code(), Some(0), "{stderr:?}");
    // The draft was counted, by its finding's kind and term only.
    let chatgpt = counts_lines(&stdout)
        .into_iter()
        .rev()
        .find(|line| line["path"] == "chatgpt")
        .unwrap_or_else(|| panic!("no counts line for chatgpt: {stdout:?}"));
    assert_eq!(chatgpt["checks"], 1, "{chatgpt}");
    assert_eq!(chatgpt["findings"], json!({"replace: deep dive": 1}), "{chatgpt}");
    for line in stdout.iter().chain(&stderr) {
        assert!(!line.contains(MARK), "{line}");
    }
}
