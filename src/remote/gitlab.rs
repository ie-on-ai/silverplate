//! The GitLab API client, over the system `curl`.
//!
//! The token travels only in curl's `--config -` stdin text, never in argv.
//! Messages are fixed texts built from the status; a response body is never
//! copied into one, so a server that echoes the token cannot leak it.

use std::fmt;
use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::Value;

use super::config::Token;

/// The transport error when the `curl` program does not exist.
pub const CURL_NOT_FOUND: &str = "curl not found";
/// The largest list file taken. Its size is checked after it is read; curl's
/// `--max-filesize` stops a larger answer sooner when it can (an older curl only
/// when the server sends a `Content-Length`).
pub const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
/// `MAX_FILE_BYTES` as curl's argument.
const MAX_FILE_BYTES_ARG: &str = "2097152";
/// The transport error when an answer is larger than `MAX_FILE_BYTES`.
pub const TOO_BIG: &str = "the answer is larger than 2 MiB";
/// The refusal for a 404: no project at that path, or the token cannot see it.
pub const PROJECT_NOT_FOUND: &str =
    "GitLab status 404: project not found, or the token cannot read it";
const PAGE_SIZE: usize = 100;
/// A tree longer than this many pages is not a packs project.
const MAX_TREE_PAGES: usize = 1000;

/// One HTTP answer.
#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// The transport. An `Err` is a transport failure (no connection, timeout,
/// no `curl`), with a message already free of the token.
pub trait Http {
    fn get(&self, url: &str) -> Result<Response, String>;
    fn post_json(&self, url: &str, body: &Value) -> Result<Response, String>;
}

/// The transport over the system `curl`.
pub struct CurlHttp {
    curl: String,
    token: Token,
}

/// A config-file value in double quotes, with curl's escapes.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

impl CurlHttp {
    pub fn new(curl: String, token: Token) -> CurlHttp {
        CurlHttp { curl, token }
    }

    /// The command-line arguments: nothing secret and no url, both go on stdin.
    pub(crate) fn args() -> Vec<&'static str> {
        // `-q` first: curl then ignores ~/.curlrc, where a `location` line would
        // follow a redirect and send the token header to another host.
        vec![
            "-q",
            "--globoff",
            "--silent",
            "--show-error",
            "--connect-timeout",
            "2",
            "--max-time",
            "10",
            // curl stops a larger answer (exit 63) when it can: an older curl only
            // when the size is announced. Sync checks a list file again after reading.
            "--max-filesize",
            MAX_FILE_BYTES_ARG,
            "--config",
            "-",
        ]
    }

    /// The request as curl config lines, written to stdin.
    pub(crate) fn config_lines(&self, url: &str, body: Option<&Value>) -> String {
        let mut s = String::new();
        s.push_str(&format!("url = {}\n", quote(url)));
        s.push_str(&format!(
            "header = {}\n",
            quote(&format!("PRIVATE-TOKEN: {}", self.token.expose()))
        ));
        s.push_str(&format!("write-out = {}\n", quote("\n%{http_code}")));
        if let Some(body) = body {
            s.push_str(&format!(
                "header = {}\n",
                quote("Content-Type: application/json")
            ));
            s.push_str(&format!("data-binary = {}\n", quote(&body.to_string())));
        }
        s
    }

    fn run(&self, url: &str, body: Option<&Value>) -> Result<Response, String> {
        let mut child = Command::new(&self.curl)
            .args(Self::args())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => CURL_NOT_FOUND.to_string(),
                _ => "could not run curl".to_string(),
            })?;
        let config = self.config_lines(url, body);
        if let Some(mut stdin) = child.stdin.take() {
            // A write failure shows up as curl's exit status below.
            let _ = stdin.write_all(config.as_bytes());
        }
        let out = child
            .wait_with_output()
            .map_err(|_| "could not read curl's answer".to_string())?;
        // 63: curl's "maximum file size exceeded".
        if out.status.code() == Some(63) {
            return Err(TOO_BIG.to_string());
        }
        if !out.status.success() {
            return Err(self.token.scrub("no connection (curl failed)"));
        }
        let stdout = out.stdout;
        let cut = stdout
            .iter()
            .rposition(|&b| b == b'\n')
            .ok_or_else(|| "curl gave no status".to_string())?;
        let code: u16 = std::str::from_utf8(&stdout[cut + 1..])
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .ok_or_else(|| "curl gave no status".to_string())?;
        if code == 0 {
            return Err("no connection".to_string());
        }
        Ok(Response {
            status: code,
            body: stdout[..cut].to_vec(),
        })
    }
}

impl Http for CurlHttp {
    fn get(&self, url: &str) -> Result<Response, String> {
        self.run(url, None)
    }

    fn post_json(&self, url: &str, body: &Value) -> Result<Response, String> {
        self.run(url, Some(body))
    }
}

/// Why a GitLab call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitlabError {
    /// No answer, a server error, a throttle, or an answer that is not GitLab.
    Unreachable(String),
    /// GitLab answered and said no (token, permission, or a hidden project).
    Refused(String),
    /// Any other unexpected answer.
    Other(String),
}

impl fmt::Display for GitlabError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GitlabError::Unreachable(m) | GitlabError::Refused(m) | GitlabError::Other(m) => {
                f.write_str(m)
            }
        }
    }
}

impl std::error::Error for GitlabError {}

/// A file in the repository tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blob {
    pub path: String,
    pub id: String,
}

/// An issue GitLab created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub iid: u64,
    pub url: String,
}

fn not_gitlab() -> GitlabError {
    GitlabError::Unreachable("answered, but not GitLab".to_string())
}

/// Turns a transport result into the body of a success, or the error its
/// status means. The messages are fixed texts: no body, no url, no header.
fn classify(result: Result<Response, String>) -> Result<Vec<u8>, GitlabError> {
    let r = match result {
        Ok(r) => r,
        Err(m) => return Err(GitlabError::Unreachable(m)),
    };
    match r.status {
        200..=299 => Ok(r.body),
        401 | 403 => Err(GitlabError::Refused(format!(
            "GitLab refused the packs token (status {})",
            r.status
        ))),
        404 => Err(GitlabError::Refused(PROJECT_NOT_FOUND.to_string())),
        300..=399 => Err(not_gitlab()),
        408 | 429 | 500..=599 => Err(GitlabError::Unreachable(format!(
            "GitLab is not answering properly (status {})",
            r.status
        ))),
        s => Err(GitlabError::Other(format!(
            "GitLab answered an unexpected status {s}"
        ))),
    }
}

/// Percent-encodes everything except `A-Z a-z 0-9 - . _ ~`.
pub(super) fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The GitLab project API, over any transport.
pub struct Gitlab<H: Http> {
    http: H,
    /// `{base}/api/v4/projects/{id}`
    project: String,
}

impl<H: Http> Gitlab<H> {
    /// `project_id` is the project path with `/` as `%2F`, or the numeric id.
    pub fn new(http: H, base_url: &str, project_id: &str) -> Gitlab<H> {
        Gitlab {
            http,
            project: format!(
                "{}/api/v4/projects/{}",
                base_url.trim_end_matches('/'),
                project_id
            ),
        }
    }

    fn get_json(&self, url: &str) -> Result<Value, GitlabError> {
        let body = classify(self.http.get(url))?;
        serde_json::from_slice(&body).map_err(|_| not_gitlab())
    }

    /// The commit id at the head of `main`.
    pub fn branch_head(&self) -> Result<String, GitlabError> {
        let v = self.get_json(&format!("{}/repository/branches/main", self.project))?;
        v["commit"]["id"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(not_gitlab)
    }

    /// Every file (not folder) at `commit`, following the pages.
    pub fn tree(&self, commit: &str) -> Result<Vec<Blob>, GitlabError> {
        let mut blobs = Vec::new();
        for page in 1..=MAX_TREE_PAGES {
            let v = self.get_json(&format!(
                "{}/repository/tree?ref={}&recursive=true&per_page={PAGE_SIZE}&page={page}",
                self.project,
                encode(commit)
            ))?;
            let entries = v.as_array().ok_or_else(not_gitlab)?;
            for e in entries {
                if e["type"].as_str() == Some("blob") {
                    let path = e["path"].as_str().ok_or_else(not_gitlab)?;
                    let id = e["id"].as_str().ok_or_else(not_gitlab)?;
                    blobs.push(Blob {
                        path: path.to_string(),
                        id: id.to_string(),
                    });
                }
            }
            if entries.len() < PAGE_SIZE {
                return Ok(blobs);
            }
        }
        Err(not_gitlab())
    }

    /// The bytes of one file at `commit`. Used only after a successful `tree`;
    /// a body that is an HTML page is a captive portal that appeared mid-sync,
    /// never list content.
    pub fn raw(&self, commit: &str, path: &str) -> Result<Vec<u8>, GitlabError> {
        let body = classify(self.http.get(&format!(
            "{}/repository/files/{}/raw?ref={}",
            self.project,
            encode(path),
            encode(commit)
        )))?;
        let head: String = String::from_utf8_lossy(&body[..body.len().min(64)])
            .trim_start()
            .to_ascii_lowercase();
        if head.starts_with("<!doctype") || head.starts_with("<html") {
            return Err(not_gitlab());
        }
        Ok(body)
    }

    /// Opens an issue; `labels` is a comma-separated list.
    pub fn create_issue(
        &self,
        title: &str,
        description: &str,
        labels: &str,
    ) -> Result<Issue, GitlabError> {
        let body = serde_json::json!({
            "title": title,
            "description": description,
            "labels": labels,
        });
        let bytes = classify(
            self.http
                .post_json(&format!("{}/issues", self.project), &body),
        )?;
        let v: Value = serde_json::from_slice(&bytes).map_err(|_| not_gitlab())?;
        match (v["iid"].as_u64(), v["web_url"].as_str()) {
            (Some(iid), Some(url)) => Ok(Issue {
                iid,
                url: url.to_string(),
            }),
            _ => Err(not_gitlab()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::config::Token;
    use crate::remote::test_http::{ok, status, FakeHttp};
    use serde_json::json;

    fn client(fake: &FakeHttp) -> Gitlab<&FakeHttp> {
        Gitlab::new(fake, "http://gl.test:8929", "acme%2Flists")
    }

    #[test]
    fn branch_head_reads_the_commit_id() {
        let fake = FakeHttp::new(vec![(
            "/repository/branches/main",
            ok(r#"{"name":"main","commit":{"id":"abc123"}}"#),
        )]);
        assert_eq!(client(&fake).branch_head().unwrap(), "abc123");
        assert_eq!(
            fake.urls.borrow()[0],
            "http://gl.test:8929/api/v4/projects/acme%2Flists/repository/branches/main"
        );
    }

    #[test]
    fn tree_follows_pages_and_keeps_blobs_only() {
        let page1: Vec<_> = (0..100)
            .map(|i| json!({"type": "blob", "path": format!("f{i}"), "id": format!("id{i}")}))
            .collect();
        let page2 = json!([
            {"type": "blob", "path": "packs/a/terms.csv", "id": "x1"},
            {"type": "tree", "path": "packs/a", "id": "t1"},
            {"type": "blob", "path": "config.toml", "id": "x2"},
        ]);
        let fake = FakeHttp::new(vec![
            ("&page=1", ok(&json!(page1).to_string())),
            ("&page=2", ok(&page2.to_string())),
        ]);
        let blobs = client(&fake).tree("abc123").unwrap();
        assert_eq!(blobs.len(), 102);
        assert_eq!(blobs[101].path, "config.toml");
        assert_eq!(blobs[100].id, "x1");
        assert!(fake.urls.borrow()[0]
            .ends_with("/repository/tree?ref=abc123&recursive=true&per_page=100&page=1"));
        assert_eq!(fake.urls.borrow().len(), 2);
    }

    #[test]
    fn raw_percent_encodes_the_path() {
        let fake = FakeHttp::new(vec![("/raw?ref=abc123", ok("term\n"))]);
        let bytes = client(&fake)
            .raw("abc123", "packs/demo/terms.csv")
            .unwrap();
        assert_eq!(bytes, b"term\n");
        assert!(fake.urls.borrow()[0]
            .ends_with("/repository/files/packs%2Fdemo%2Fterms.csv/raw?ref=abc123"));
    }

    #[test]
    fn statuses_are_classified() {
        let probe = |r: Result<Response, String>| {
            let fake = FakeHttp::new(vec![("/branches/main", r)]);
            client(&fake).branch_head().unwrap_err()
        };
        assert!(matches!(probe(status(401, "")), GitlabError::Refused(_)));
        assert!(matches!(probe(status(403, "")), GitlabError::Refused(_)));
        match probe(status(404, "")) {
            GitlabError::Refused(m) => assert!(m.contains("cannot read it"), "{m}"),
            e => panic!("{e:?}"),
        }
        for code in [502, 503, 429, 408, 500] {
            assert!(
                matches!(probe(status(code, "")), GitlabError::Unreachable(_)),
                "{code}"
            );
        }
        assert!(matches!(probe(status(400, "")), GitlabError::Other(_)));
        assert!(matches!(
            probe(Err("no connection".into())),
            GitlabError::Unreachable(_)
        ));
    }

    #[test]
    fn a_200_that_is_not_json_is_unreachable() {
        let html = "<html><body>Sign in to the guest network</body></html>";
        let fake = FakeHttp::new(vec![("/branches/main", ok(html)), ("&page=1", ok(html))]);
        match client(&fake).branch_head().unwrap_err() {
            GitlabError::Unreachable(m) => assert_eq!(m, "answered, but not GitLab"),
            e => panic!("{e:?}"),
        }
        assert!(matches!(
            client(&fake).tree("abc123").unwrap_err(),
            GitlabError::Unreachable(_)
        ));
        // JSON of the wrong shape counts the same.
        let fake = FakeHttp::new(vec![("/branches/main", ok(r#"{"commit":{}}"#))]);
        assert!(matches!(
            client(&fake).branch_head().unwrap_err(),
            GitlabError::Unreachable(_)
        ));
    }

    #[test]
    fn a_refused_message_never_carries_the_token_or_the_body() {
        let body = r#"{"message":"401 Unauthorized: bad token S3CRET-TOKEN"}"#;
        let fake = FakeHttp::new(vec![("/branches/main", status(401, body))]);
        let text = client(&fake).branch_head().unwrap_err().to_string();
        assert!(!text.contains("S3CRET-TOKEN"), "{text}");
        assert!(!text.contains("Unauthorized"), "{text}");
        assert!(!text.contains("message"), "{text}");
    }

    #[test]
    fn create_issue_posts_json_and_reads_the_number() {
        let fake = FakeHttp::new(vec![(
            "/issues",
            Ok(Response {
                status: 201,
                body: br#"{"iid":7,"web_url":"http://gl.test:8929/acme/lists/-/issues/7"}"#
                    .to_vec(),
            }),
        )]);
        let issue = client(&fake)
            .create_issue("A title", "A body", "words,request")
            .unwrap();
        assert_eq!(issue.iid, 7);
        assert_eq!(issue.url, "http://gl.test:8929/acme/lists/-/issues/7");
        let posted = fake.posted.borrow();
        assert_eq!(posted[0]["title"], "A title");
        assert_eq!(posted[0]["description"], "A body");
        assert_eq!(posted[0]["labels"], "words,request");
    }

    #[test]
    fn curl_gets_the_token_on_stdin_not_in_argv() {
        let http = CurlHttp::new("curl".into(), Token::new("SECRET".into()));
        let url = "http://gl.test:8929/api/v4/projects/x";
        let args = CurlHttp::args();
        assert_eq!(args[0], "-q", "-q must come first so ~/.curlrc is ignored");
        assert!(args.contains(&"--globoff"));
        let at = args.iter().position(|a| *a == "--max-filesize").unwrap();
        assert_eq!(args[at + 1], MAX_FILE_BYTES.to_string());
        for a in args {
            assert!(!a.contains("SECRET") && !a.contains("gl.test"), "{a}");
        }
        let cfg = http.config_lines(url, None);
        assert!(cfg.contains("header = \"PRIVATE-TOKEN: SECRET\""), "{cfg}");
        assert!(cfg.contains(&format!("url = \"{url}\"")), "{cfg}");
        assert!(!cfg.contains("data-binary"));
    }

    #[test]
    fn the_config_quoting_escapes_quotes_newlines_and_backslashes() {
        let http = CurlHttp::new("curl".into(), Token::new("SECRET".into()));
        let body = json!({"t": "a\"b\nc\\d"});
        let cfg = http.config_lines("http://h/x", Some(&body));
        // The JSON text is {"t":"a\"b\nc\\d"}; the config escapes it once more.
        assert!(
            cfg.contains(r#"data-binary = "{\"t\":\"a\\\"b\\nc\\\\d\"}""#),
            "{cfg}"
        );
        assert!(cfg.contains("Content-Type: application/json"));
    }

    #[test]
    fn raw_refuses_a_portal_page_served_as_content() {
        for body in [
            "<html><body>Sign in</body></html>",
            "  \n<!DOCTYPE html><p>x",
            "<HTML>",
        ] {
            let fake = FakeHttp::new(vec![("/raw?ref=abc123", ok(body))]);
            match client(&fake).raw("abc123", "config.toml").unwrap_err() {
                GitlabError::Unreachable(m) => assert_eq!(m, "answered, but not GitLab"),
                e => panic!("{e:?}"),
            }
        }
    }

    #[test]
    fn a_redirect_is_a_portal_not_an_answer() {
        for code in [301, 302, 303, 307] {
            let fake = FakeHttp::new(vec![("/branches/main", status(code, ""))]);
            match client(&fake).branch_head().unwrap_err() {
                GitlabError::Unreachable(m) => assert_eq!(m, "answered, but not GitLab"),
                e => panic!("{code}: {e:?}"),
            }
        }
    }

    #[test]
    fn tree_stops_at_the_page_cap() {
        let full: Vec<_> = (0..100)
            .map(|i| json!({"type": "blob", "path": format!("f{i}"), "id": "i"}))
            .collect();
        struct Endless(String);
        impl Http for Endless {
            fn get(&self, _: &str) -> Result<Response, String> {
                Ok(Response {
                    status: 200,
                    body: self.0.clone().into_bytes(),
                })
            }
            fn post_json(&self, _: &str, _: &serde_json::Value) -> Result<Response, String> {
                unreachable!()
            }
        }
        let gl = Gitlab::new(Endless(json!(full).to_string()), "http://h", "p");
        match gl.tree("abc").unwrap_err() {
            GitlabError::Unreachable(m) => assert_eq!(m, "answered, but not GitLab"),
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn a_missing_curl_is_named_and_other_spawn_failures_are_not() {
        let token = || Token::new("SECRET".into());
        let missing = CurlHttp::new("/nonexistent/curl".into(), token());
        assert_eq!(
            missing.get("http://127.0.0.1:9/x").unwrap_err(),
            CURL_NOT_FOUND
        );
        // A folder exists but cannot be run: not "not found".
        let dir = tempfile::TempDir::new().unwrap();
        let folder = CurlHttp::new(dir.path().display().to_string(), token());
        assert_eq!(
            folder.get("http://127.0.0.1:9/x").unwrap_err(),
            "could not run curl"
        );
    }

    /// A stand-in `curl` that reads its config and exits with `code`.
    #[cfg(unix)]
    fn fake_curl(dir: &std::path::Path, code: u8) -> String {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("curl");
        std::fs::write(&path, format!("#!/bin/sh\ncat >/dev/null\nexit {code}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.display().to_string()
    }

    #[cfg(unix)]
    #[test]
    fn an_answer_over_the_size_limit_is_named() {
        let dir = tempfile::TempDir::new().unwrap();
        let token = || Token::new("SECRET".into());
        // 63 is curl's "maximum file size exceeded".
        let big = CurlHttp::new(fake_curl(dir.path(), 63), token());
        assert_eq!(big.get("http://127.0.0.1:9/x").unwrap_err(), TOO_BIG);
        let other = tempfile::TempDir::new().unwrap();
        let failed = CurlHttp::new(fake_curl(other.path(), 7), token());
        assert_eq!(
            failed.get("http://127.0.0.1:9/x").unwrap_err(),
            "no connection (curl failed)"
        );
    }
}
