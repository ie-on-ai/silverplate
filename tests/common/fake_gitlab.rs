//! A std-only fake of the GitLab project API, for integration tests.
//!
//! One thread per connection, `Connection: close`, routes by prefix. Dumb on
//! purpose: it parses the request line, the headers and a `Content-Length` body.

use std::collections::hash_map::DefaultHasher;
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

type Headers = Vec<(String, String)>;

#[derive(Default)]
struct State {
    head: String,
    files: BTreeMap<String, Vec<u8>>,
    token: Option<String>,
    fail_raw_after: Option<usize>,
    raw_count: usize,
    html: bool,
    issues: Vec<serde_json::Value>,
    requests: Vec<(String, Headers)>,
}

pub struct FakeGitlab {
    addr: SocketAddr,
    project: String,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

fn blob_id(bytes: &[u8]) -> String {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| percent_decode(v))
    })
}

struct Reply {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

fn json_reply(status: u16, v: serde_json::Value) -> Reply {
    Reply {
        status,
        content_type: "application/json",
        body: v.to_string().into_bytes(),
    }
}

fn handle(mut stream: TcpStream, project: &str, state: &Mutex<State>, base: &str) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let mut headers: Headers = Vec::new();
    let mut length = 0usize;
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).unwrap_or(0) == 0 {
            break;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            let (k, v) = (k.trim().to_string(), v.trim().to_string());
            if k.eq_ignore_ascii_case("content-length") {
                length = v.parse().unwrap_or(0);
            }
            headers.push((k, v));
        }
    }
    let mut body = vec![0u8; length];
    if length > 0 {
        let _ = reader.read_exact(&mut body);
    }

    let reply = {
        let mut st = state.lock().unwrap();
        st.requests.push((target.clone(), headers.clone()));
        route(&mut st, project, base, &method, &target, &headers, &body)
    };
    let text = match reply.status {
        200 => "OK",
        201 => "Created",
        401 => "Unauthorized",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "Status",
    };
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.status,
        text,
        reply.content_type,
        reply.body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&reply.body);
    let _ = stream.flush();
}

fn route(
    st: &mut State,
    project: &str,
    base: &str,
    method: &str,
    target: &str,
    headers: &Headers,
    body: &[u8],
) -> Reply {
    if st.html {
        return Reply {
            status: 200,
            content_type: "text/html",
            body: b"<html><body>Sign in to continue</body></html>".to_vec(),
        };
    }
    if let Some(expected) = &st.token {
        let sent = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("private-token"))
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        if &sent != expected {
            // Echoes the sent token on purpose, to test that clients scrub it.
            return json_reply(
                401,
                serde_json::json!({"message": format!("401 Unauthorized: token {sent}")}),
            );
        }
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let prefix = format!("/api/v4/projects/{project}");
    let Some(rest) = path.strip_prefix(prefix.as_str()) else {
        return json_reply(404, serde_json::json!({"message": "404 Project Not Found"}));
    };
    if method == "GET" && rest == "/repository/branches/main" {
        return json_reply(
            200,
            serde_json::json!({"name": "main", "commit": {"id": st.head}}),
        );
    }
    if method == "GET" && rest == "/repository/tree" {
        let per_page: usize = query_param(query, "per_page")
            .and_then(|v| v.parse().ok())
            .unwrap_or(20);
        let page: usize = query_param(query, "page")
            .and_then(|v| v.parse().ok())
            .unwrap_or(1);
        let entries: Vec<_> = st
            .files
            .iter()
            .skip(per_page * (page - 1))
            .take(per_page)
            .map(|(p, b)| {
                serde_json::json!({
                    "id": blob_id(b),
                    "name": p.rsplit('/').next().unwrap_or(p),
                    "type": "blob",
                    "path": p,
                    "mode": "100644",
                })
            })
            .collect();
        return json_reply(200, serde_json::Value::Array(entries));
    }
    if method == "GET" {
        if let Some(file) = rest
            .strip_prefix("/repository/files/")
            .and_then(|r| r.strip_suffix("/raw"))
        {
            st.raw_count += 1;
            if st.fail_raw_after.is_some_and(|n| st.raw_count >= n) {
                return json_reply(500, serde_json::json!({"message": "500 broken"}));
            }
            return match st.files.get(&percent_decode(file)) {
                Some(bytes) => Reply {
                    status: 200,
                    content_type: "application/octet-stream",
                    body: bytes.clone(),
                },
                None => json_reply(404, serde_json::json!({"message": "404 File Not Found"})),
            };
        }
    }
    if method == "POST" && rest == "/issues" {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else {
            return json_reply(400, serde_json::json!({"message": "400 Bad Request"}));
        };
        st.issues.push(v);
        let iid = st.issues.len();
        return json_reply(
            201,
            serde_json::json!({"iid": iid, "web_url": format!("{base}/-/issues/{iid}")}),
        );
    }
    json_reply(404, serde_json::json!({"message": "404 Not Found"}))
}

impl FakeGitlab {
    /// Starts on `127.0.0.1:0`; `project` is the decoded path, e.g. `acme/lists`.
    pub fn start(project: &str) -> FakeGitlab {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let encoded = project.replace('/', "%2F");
        let state = Arc::new(Mutex::new(State {
            head: "0".repeat(40),
            ..State::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let base = format!("http://{addr}/{project}");
        let thread = {
            let (state, stop) = (state.clone(), stop.clone());
            std::thread::spawn(move || {
                for conn in listener.incoming() {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(stream) = conn else { continue };
                    let (state, encoded, base) = (state.clone(), encoded.clone(), base.clone());
                    std::thread::spawn(move || handle(stream, &encoded, &state, &base));
                }
            })
        };
        FakeGitlab {
            addr,
            project: project.to_string(),
            state,
            stop,
            thread: Some(thread),
        }
    }

    /// The project's web URL.
    pub fn url(&self) -> String {
        format!("http://{}/{}", self.addr, self.project)
    }

    pub fn set_head(&self, sha: &str) {
        self.state.lock().unwrap().head = sha.to_string();
    }

    pub fn put_file(&self, path: &str, bytes: &[u8]) {
        self.state
            .lock()
            .unwrap()
            .files
            .insert(path.to_string(), bytes.to_vec());
    }

    pub fn remove_file(&self, path: &str) {
        self.state.lock().unwrap().files.remove(path);
    }

    /// Any other `PRIVATE-TOKEN` gets 401, whose body echoes the sent token.
    pub fn require_token(&self, tok: &str) {
        self.state.lock().unwrap().token = Some(tok.to_string());
    }

    /// The `n`-th raw request (1-based) and later ones get 500.
    pub fn fail_raw_after(&self, n: usize) {
        let mut st = self.state.lock().unwrap();
        st.fail_raw_after = Some(n);
        st.raw_count = 0;
    }

    /// Every route answers 200 with an HTML page, like a captive portal.
    pub fn html_instead(&self) {
        self.state.lock().unwrap().html = true;
    }

    /// The JSON bodies posted to the issues route.
    pub fn issues(&self) -> Vec<serde_json::Value> {
        self.state.lock().unwrap().issues.clone()
    }

    /// Every request: the target (path and query) and its headers.
    pub fn requests(&self) -> Vec<(String, Vec<(String, String)>)> {
        self.state.lock().unwrap().requests.clone()
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept loop so it sees the flag.
        let _ = TcpStream::connect(self.addr);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for FakeGitlab {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// A project URL on a port that was bound and then closed: nothing answers.
pub fn closed_port_url() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    format!("http://127.0.0.1:{port}/acme/lists")
}
