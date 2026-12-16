//! Check-then-fetch: keeps the local copy in step with `main` on GitLab, and
//! falls back to the copy, with a dated warning, when GitLab is out of reach.
//!
//! Each check asks for the head of `main`. The commit of the copy: the copy is
//! used. A new commit: its tree is read, only the files whose blob id changed
//! are fetched (the rest are copied from the previous snapshot), the staged
//! folder is verified, and only a folder that loads is promoted. A commit that
//! does not load, or breaks a path rule or a size limit, is held back and the
//! previous copy stays in use; it is an error only when there is no copy.
//!
//! The clock is the caller's: every call takes the epoch and an `Instant`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf, MAIN_SEPARATOR};
use std::time::{Duration, Instant};

use super::config::{format_date, Token};
use super::gitlab::{
    Blob, Gitlab, GitlabError, Http, CURL_NOT_FOUND, MAX_FILE_BYTES, PROJECT_NOT_FOUND, TOO_BIG,
};
use super::store::{Copy, Store};
use crate::lists::verify_config;

/// Path → blob id of every file in a snapshot; the only file this module adds.
const MANIFEST: &str = ".silverplate-manifest.json";
const MAX_FILES: usize = 500;
/// Characters of a commit id shown in a message.
const SHORT: usize = 8;
const REFUSED_PATH: &str = "refused a file path from GitLab";
const HOW_TO_GET_A_COPY: &str = "try again when GitLab can be reached, or import a copy with \
                                 `silverplate packs import`";
const NO_PROJECT: &str = "GitLab answered 404 for the packs project: it may not exist at \
                          SILVERPLATE_PACKS_URL, or the packs token cannot read it; check \
                          SILVERPLATE_PACKS_URL and the token";

/// The folder to load the lists from, and what to tell the reader about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Synced {
    pub dir: PathBuf,
    pub warnings: Vec<String>,
}

/// The lists cannot be used (no copy and no GitLab, a refused token, a bad tree).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncError(pub String);

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SyncError {}

/// What `sync_now` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// `main` has not moved since the copy.
    Unchanged(Copy),
    /// The copy now holds the head of `main`; the number of files fetched or removed.
    Updated(Copy, usize),
    /// GitLab could not be used; the copy is unchanged. The text is the warning.
    Offline(Copy, String),
    /// The head of `main` was not taken (it does not load, or breaks a limit);
    /// the copy is unchanged. The text is the warning.
    HeldBack(Copy, String),
}

/// Why GitLab could not be used: `None` is plain "not reachable"; a detail
/// ("curl not found", an unexpected status) is shown after it.
type Why = Option<String>;

/// What one check-then-fetch found.
enum Step {
    Unchanged(Copy),
    Updated(Copy, usize),
    HeldBack(Copy, String),
    /// GitLab could not be used; the copy, if there is one.
    Outage(Option<Copy>, Why),
    /// GitLab answered, but there are no lists to use: a refused token (never
    /// the copy), a bad head and no copy, or the copy could not be written.
    Unusable(SyncError),
}

impl Step {
    fn into_result(self) -> Result<Synced, SyncError> {
        match self {
            Step::Unchanged(c) | Step::Updated(c, _) => Ok(Synced {
                dir: c.dir,
                warnings: vec![],
            }),
            Step::HeldBack(c, warning) => Ok(Synced {
                dir: c.dir,
                warnings: vec![warning],
            }),
            Step::Outage(copy, why) => outage(copy, why.as_deref()),
            Step::Unusable(e) => Err(e),
        }
    }
}

/// Why a new head is not taken.
enum Hold {
    /// The staged folder does not load; the text is its first problem.
    DoesNotLoad(String),
    /// The tree breaks a rule (a path, a limit); the text says which.
    Breaks(String),
}

/// The last check, for the throttle.
enum Last {
    /// GitLab answered: this result, lists or error, is replayed until `recheck_ok` has passed.
    Answered(Instant, Result<Synced, SyncError>),
    /// GitLab could not be used: it is not asked again until `recheck_failed` has passed.
    Outage(Instant, Why),
}

/// Why filling the staging folder stopped.
enum FillError {
    Gitlab(GitlabError),
    Breaks(String),
    Io(SyncError),
}

/// Keeps one store in step with one GitLab project.
pub struct Syncer<H: Http> {
    gitlab: Gitlab<H>,
    store: Store,
    token: Token,
    recheck_ok: Duration,
    recheck_failed: Duration,
    last: Option<Last>,
    /// The head last held back and its warning without the copy's date, so the
    /// same head is not fetched again.
    held: Option<(String, String)>,
}

impl<H: Http> Syncer<H> {
    /// `recheck_ok`: how long a result GitLab gave is reused (0 for the CLI and
    /// MCP). `recheck_failed`: how long GitLab is left alone after an outage.
    pub fn new(
        gitlab: Gitlab<H>,
        store: Store,
        token: Token,
        recheck_ok: Duration,
        recheck_failed: Duration,
    ) -> Syncer<H> {
        Syncer {
            gitlab,
            store,
            token,
            recheck_ok,
            recheck_failed,
            last: None,
            held: None,
        }
    }

    /// The folder for the next list load, checked against GitLab unless the
    /// throttle says the last answer still holds. Whatever GitLab answered
    /// (lists, a held-back head, or an error such as a refused token or a bad
    /// head with no copy) is replayed for `recheck_ok`; an outage, copy or not,
    /// for `recheck_failed`. A replayed refusal is still the error, never the copy.
    pub fn resolve(&mut self, now_epoch: u64, now: Instant) -> Result<Synced, SyncError> {
        let since = |at: &Instant| now.saturating_duration_since(*at);
        match &self.last {
            Some(Last::Answered(at, result))
                if since(at) < self.recheck_ok
                    && result.as_ref().map_or(true, |s| s.dir.is_dir()) =>
            {
                return result.clone();
            }
            Some(Last::Outage(at, why)) if since(at) < self.recheck_failed => {
                // GitLab is not asked; the copy is read again, so an import shows at once.
                let current = self.store.read_current().map_err(SyncError)?;
                return self.scrubbed(outage(current, why.as_deref()));
            }
            _ => {}
        }
        let step = self.sync_once(now_epoch);
        let outage_why = match &step {
            Step::Outage(_, why) => Some(why.clone()),
            _ => None,
        };
        let result = self.scrubbed(step.into_result());
        self.last = match outage_why {
            Some(why) => Some(Last::Outage(now, why)),
            None => Some(Last::Answered(now, result.clone())),
        };
        result
    }

    /// One check-then-fetch, whatever the throttle says (`packs sync`).
    pub fn sync_now(&mut self, now_epoch: u64) -> Result<Outcome, SyncError> {
        let step = self.sync_once(now_epoch);
        let scrub = |text: &str| self.token.scrub(text);
        match step {
            Step::Unchanged(c) => Ok(Outcome::Unchanged(c)),
            Step::Updated(c, changed) => Ok(Outcome::Updated(c, changed)),
            Step::HeldBack(c, warning) => Ok(Outcome::HeldBack(c, scrub(&warning))),
            Step::Outage(Some(c), why) => {
                let warning = scrub(&outage_warning(&c, why.as_deref()));
                Ok(Outcome::Offline(c, warning))
            }
            Step::Outage(None, why) => Err(SyncError(scrub(&no_copy(why.as_deref())))),
            Step::Unusable(e) => Err(SyncError(scrub(&e.0))),
        }
    }

    /// Every outward text with the token masked.
    fn scrubbed(&self, result: Result<Synced, SyncError>) -> Result<Synced, SyncError> {
        match result {
            Ok(Synced { dir, warnings }) => Ok(Synced {
                dir,
                warnings: warnings.iter().map(|w| self.token.scrub(w)).collect(),
            }),
            Err(SyncError(m)) => Err(SyncError(self.token.scrub(&m))),
        }
    }

    fn sync_once(&mut self, now_epoch: u64) -> Step {
        let tx = match self.store.transaction() {
            Ok(tx) => tx,
            Err(e) => return Step::Unusable(SyncError(e)),
        };
        let any = match tx.read_any_current() {
            Ok(copy) => copy,
            Err(e) => return Step::Unusable(SyncError(e)),
        };
        let mismatch = any.as_ref().is_some_and(|c| !tx.source_matches(c.source.as_ref()));
        let current = if mismatch { None } else { any };
        let head = match self.gitlab.branch_head() {
            Ok(head) if is_commit_id(&head) => head,
            // An answer whose commit id is not one is not GitLab.
            Ok(_) if mismatch => return Step::Unusable(SyncError("packs cache source differs or is unknown; sync online or use a separate cache".into())),
            Ok(_) => return Step::Outage(current, None),
            Err(_) if mismatch => return Step::Unusable(SyncError("packs cache source differs or is unknown; sync online or use a separate cache".into())),
            Err(e) => return failed(current, e),
        };
        if let Some(cur) = &current {
            if cur.commit == head {
                self.held = None;
                // Only raises `checked_at`; a failed write costs an older date, nothing more.
                let _ = tx.touch_checked(cur, now_epoch);
                let copy = self
                    .store
                    .current()
                    .filter(|c| c.commit == head)
                    .unwrap_or_else(|| cur.clone());
                return Step::Unchanged(copy);
            }
            if let Some((held, lead)) = &self.held {
                if *held == head {
                    return Step::HeldBack(cur.clone(), held_warning(lead, cur));
                }
            }
        }
        let blobs = match self.gitlab.tree(&head) {
            Ok(blobs) => blobs,
            Err(e) => return failed(current, e),
        };
        let wanted = match select(blobs) {
            Ok(wanted) => wanted,
            Err(reason) => return self.hold(current, &head, Hold::Breaks(reason)),
        };
        let staged = match tx.staging() {
            Ok(staged) => staged,
            Err(e) => return Step::Unusable(SyncError(e)),
        };
        let changed = match self.fill(&staged, &head, &wanted, current.as_ref()) {
            Ok(changed) => changed,
            Err(e) => {
                let _ = fs::remove_dir_all(&staged);
                return match e {
                    FillError::Gitlab(e) => failed(current, e),
                    FillError::Breaks(reason) => self.hold(current, &head, Hold::Breaks(reason)),
                    FillError::Io(e) => Step::Unusable(e),
                };
            }
        };
        if let Some(first) = verify_config(&staged).first() {
            let first = relative(first, &staged);
            let _ = fs::remove_dir_all(&staged);
            return self.hold(current, &head, Hold::DoesNotLoad(first));
        }
        match tx.promote(&staged, &head, now_epoch, now_epoch) {
            Ok(copy) => {
                self.held = None;
                Step::Updated(copy, changed)
            }
            Err(e) => {
                let _ = fs::remove_dir_all(&staged);
                Step::Unusable(SyncError(format!("cannot keep the new word lists: {e}")))
            }
        }
    }

    /// A head that is not taken: held back (and remembered) when there is a
    /// copy to keep using, an error when there is none.
    fn hold(&mut self, current: Option<Copy>, head: &str, hold: Hold) -> Step {
        let short = &head[..head.len().min(SHORT)];
        let (lead, alone) = match hold {
            Hold::DoesNotLoad(first) => {
                let lead = format!("the newest word lists (commit {short}) do not load: {first}");
                let alone = format!("{lead}; there is no earlier copy to use");
                (lead, alone)
            }
            Hold::Breaks(reason) => (
                format!("the newest word lists (commit {short}) were held back: {reason}"),
                reason,
            ),
        };
        match current {
            Some(prev) => {
                let warning = held_warning(&lead, &prev);
                self.held = Some((head.to_string(), lead));
                Step::HeldBack(prev, warning)
            }
            None => Step::Unusable(SyncError(alone)),
        }
    }

    /// Writes `wanted` into `staged`: a file whose blob id matches the previous
    /// snapshot's manifest is copied from it, any other is fetched. Returns the
    /// number of files fetched or removed.
    fn fill(
        &self,
        staged: &Path,
        head: &str,
        wanted: &[Blob],
        prev: Option<&Copy>,
    ) -> Result<usize, FillError> {
        let old = prev.map(|c| read_manifest(&c.dir)).unwrap_or_default();
        let mut manifest = BTreeMap::new();
        let mut fetched = 0;
        for blob in wanted {
            let target = staged.join(&blob.path);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| write_error(parent, e))?;
            }
            let reused = match prev {
                Some(c) if old.get(&blob.path) == Some(&blob.id) => {
                    fs::copy(c.dir.join(&blob.path), &target).is_ok()
                }
                _ => false,
            };
            if !reused {
                let bytes = match self.gitlab.raw(head, &blob.path) {
                    Ok(bytes) if bytes.len() <= MAX_FILE_BYTES => bytes,
                    Ok(_) => return Err(FillError::Breaks(too_big(&blob.path))),
                    // curl's --max-filesize stopped it before it was read.
                    Err(GitlabError::Unreachable(m)) if m == TOO_BIG => {
                        return Err(FillError::Breaks(too_big(&blob.path)))
                    }
                    Err(e) => return Err(FillError::Gitlab(e)),
                };
                fs::write(&target, bytes).map_err(|e| write_error(&target, e))?;
                fetched += 1;
            }
            manifest.insert(blob.path.clone(), blob.id.clone());
        }
        let removed = old.keys().filter(|p| !manifest.contains_key(*p)).count();
        let json = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| FillError::Io(SyncError(e.to_string())))?;
        let path = staged.join(MANIFEST);
        fs::write(&path, json).map_err(|e| write_error(&path, e))?;
        Ok(fetched + removed)
    }
}

/// Copy-only mode: the current copy, never GitLab. The date shown is the last
/// time GitLab confirmed the copy.
pub fn copy_only(store: &Store) -> Result<Synced, SyncError> {
    match store.read_current().map_err(SyncError)? {
        Some(c) => Ok(Synced {
            warnings: { let mut warnings = vec![format!(
                "word lists from {} (copy imported by hand; GitLab is not used on this PC)",
                format_date(c.checked_at)
            )];
            if c.source.is_none() { warnings.push("word-list source unknown (legacy copy); import a new source-bound export".into()); }
            warnings },
            dir: c.dir,
        }),
        None => Err(SyncError(
            "no word lists on this PC yet (GitLab is not used on this PC); import a copy with \
             `silverplate packs import`"
                .to_string(),
        )),
    }
}

/// What a failed GitLab call means: an outage, or (a refused token) an error.
fn failed(current: Option<Copy>, e: GitlabError) -> Step {
    match e {
        GitlabError::Unreachable(m) if m == CURL_NOT_FOUND => Step::Outage(current, Some(m)),
        GitlabError::Unreachable(_) => Step::Outage(current, None),
        GitlabError::Other(m) => Step::Outage(current, Some(m)),
        GitlabError::Refused(m) if m == PROJECT_NOT_FOUND => {
            Step::Unusable(SyncError(NO_PROJECT.to_string()))
        }
        // "GitLab refused the packs token (status 401)"
        GitlabError::Refused(m) => Step::Unusable(SyncError(format!("{m}; ask for a new one"))),
    }
}

/// The copy with the dated warning, or the "no copy" error.
fn outage(copy: Option<Copy>, why: Option<&str>) -> Result<Synced, SyncError> {
    match copy {
        Some(c) => Ok(Synced {
            warnings: vec![outage_warning(&c, why)],
            dir: c.dir,
        }),
        None => Err(SyncError(no_copy(why))),
    }
}

fn outage_warning(copy: &Copy, why: Option<&str>) -> String {
    let detail = why.map(|d| format!(", {d}")).unwrap_or_default();
    format!(
        "word lists from {} (GitLab not reachable{detail})",
        format_date(copy.checked_at)
    )
}

fn no_copy(why: Option<&str>) -> String {
    let detail = why.map(|d| format!(" ({d})")).unwrap_or_default();
    format!("no word lists yet and GitLab is not reachable{detail}; {HOW_TO_GET_A_COPY}")
}

fn held_warning(lead: &str, copy: &Copy) -> String {
    format!(
        "{lead}; using the copy from {}",
        format_date(copy.checked_at)
    )
}

fn too_big(path: &str) -> String {
    format!("{path} in the packs repo is larger than 2 MiB, the limit for one file")
}

/// A commit id as `Store` accepts it: lowercase hex.
fn is_commit_id(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Any tree path: relative, never `..`, every component a plain name. A path
/// outside the lists is never written, so this is all it needs.
fn stays_inside(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.split('/').any(|seg| seg == "..")
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

/// A path in the lists, which is written on every PC, Windows too: no empty
/// segment, none ending in `.` or a space (so no `.` or `..`), no `\`, `:` or
/// control character, and no Windows device name.
fn safe_list_path(path: &str) -> bool {
    path.split('/').all(|seg| {
        !seg.is_empty()
            && !seg.ends_with(['.', ' '])
            && !seg.contains(['\\', ':'])
            && !seg.chars().any(char::is_control)
            && !is_device_name(seg)
    })
}

/// `CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`, in any case and
/// with any extension (`con.csv`, `lpt9.tar.gz`).
fn is_device_name(seg: &str) -> bool {
    let stem = seg
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let numbered = stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && matches!(stem.as_bytes()[3], b'1'..=b'9');
    numbered || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
}

/// The files that make the copy: `config.toml`, `packs/` and `readers/`.
fn in_copy(path: &str) -> bool {
    path == "config.toml" || path.starts_with("packs/") || path.starts_with("readers/")
}

/// The blobs to copy, after every path in the tree is checked; `Err` says why
/// the tree is not taken.
fn select(blobs: Vec<Blob>) -> Result<Vec<Blob>, String> {
    let sound = |b: &Blob| stays_inside(&b.path) && (!in_copy(&b.path) || safe_list_path(&b.path));
    if !blobs.iter().all(sound) {
        return Err(REFUSED_PATH.to_string());
    }
    let wanted: Vec<Blob> = blobs.into_iter().filter(|b| in_copy(&b.path)).collect();
    if wanted.len() > MAX_FILES {
        return Err(format!(
            "the packs repo has {} list files, over the limit of {MAX_FILES} files",
            wanted.len()
        ));
    }
    Ok(wanted)
}

/// The previous snapshot's manifest; empty (fetch everything) when missing or damaged.
fn read_manifest(dir: &Path) -> BTreeMap<String, String> {
    fs::read_to_string(dir.join(MANIFEST))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// The first line of a problem (a TOML error quotes the file below it), with the
/// staging folder cut off, so it names the file in the repo or the export.
pub(crate) fn relative(problem: &str, staged: &Path) -> String {
    let line = problem.lines().next().unwrap_or_default();
    line.replace(&format!("{}{MAIN_SEPARATOR}", staged.display()), "")
}

fn write_error(path: &Path, e: std::io::Error) -> FillError {
    FillError::Io(SyncError(format!("cannot write {}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    /// `rel`, written with `/`, as this system prints a path.
    fn native(rel: &str) -> String {
        rel.replace('/', std::path::MAIN_SEPARATOR_STR)
    }

    use super::*;
    use crate::lists::verify_config;
    use crate::remote::gitlab::{encode, Response, CURL_NOT_FOUND, TOO_BIG};
    use crate::remote::test_http::{ok, status, FakeHttp};
    use serde_json::json;
    use std::fs;
    use std::path::Path;
    use tempfile::TempDir;

    type Reply = Result<Response, String>;

    const TOKEN: &str = "S3CRET-TOKEN";
    /// 2026-11-12 10:00 UTC.
    const NOW: u64 = 1_794_441_600 + 36_000;
    const DAY: u64 = 86_400;
    const UNREACHABLE: &str = "word lists from 2026-11-12 (GitLab not reachable)";
    const RAW: &str = "/raw?ref=";

    fn commit(n: u8) -> String {
        format!("{n:x}{n:x}").repeat(20)
    }

    const TERMS: &str = "term,regex,gloss,action\nfleet,,all tools,replace\n";

    /// A sound packs repo: one default pack, one reader, and a file outside the copy.
    fn sound() -> Vec<(String, String)> {
        [
            ("config.toml", "default_packs = [\"packs/demo\"]\n"),
            (
                "packs/demo/pack.toml",
                "name = \"demo\"\nlists = [\"terms.csv\"]\n",
            ),
            ("packs/demo/terms.csv", TERMS),
            (
                "readers/x/pack.toml",
                "name = \"x\"\nlists = [\"terms.csv\"]\naudience = \"engineer\"\n",
            ),
            (
                "readers/x/terms.csv",
                "term,regex,gloss,action\nyield,,,explain\n",
            ),
            ("README.md", "not a list\n"),
        ]
        .iter()
        .map(|(p, b)| (p.to_string(), b.to_string()))
        .collect()
    }

    fn with(mut files: Vec<(String, String)>, path: &str, body: &str) -> Vec<(String, String)> {
        files.retain(|(p, _)| p != path);
        files.push((path.to_string(), body.to_string()));
        files
    }

    fn without(mut files: Vec<(String, String)>, path: &str) -> Vec<(String, String)> {
        files.retain(|(p, _)| p != path);
        files
    }

    /// A blob id from the content, as git's is.
    fn blob_id(body: &str) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in body.bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        format!("{h:016x}")
    }

    /// The replies of a GitLab whose `main` is `head` holding `files`.
    fn repo(head: &str, files: &[(String, String)]) -> Vec<(String, Reply)> {
        let mut replies = vec![(
            "/repository/branches/main".to_string(),
            ok(&json!({"name": "main", "commit": {"id": head}}).to_string()),
        )];
        let mut entries: Vec<serde_json::Value> =
            vec![json!({"type": "tree", "path": "packs", "id": "t0"})];
        entries.extend(
            files
                .iter()
                .map(|(p, b)| json!({"type": "blob", "path": p, "id": blob_id(b)})),
        );
        let pages: Vec<&[serde_json::Value]> = entries.chunks(100).collect();
        let last = if entries.len().is_multiple_of(100) {
            pages.len() + 1
        } else {
            pages.len()
        };
        for page in 1..=last {
            let body = pages.get(page - 1).map(|p| p.to_vec()).unwrap_or_default();
            replies.push((
                format!("/repository/tree?ref={head}&recursive=true&per_page=100&page={page}"),
                ok(&json!(body).to_string()),
            ));
        }
        for (p, b) in files {
            replies.push((
                format!("/repository/files/{}/raw?ref={head}", encode(p)),
                ok(b),
            ));
        }
        replies
    }

    fn syncer_with<'a>(
        fake: &'a FakeHttp,
        cache: &Path,
        recheck_ok: Duration,
    ) -> Syncer<&'a FakeHttp> {
        Syncer::new(
            Gitlab::new(fake, "http://gl.test:8929", "acme%2Flists"),
            Store::new(cache.to_path_buf()),
            Token::new(TOKEN.to_string()),
            recheck_ok,
            Duration::from_secs(30),
        )
    }

    fn syncer<'a>(fake: &'a FakeHttp, cache: &Path) -> Syncer<&'a FakeHttp> {
        syncer_with(fake, cache, Duration::ZERO)
    }

    fn store(cache: &Path) -> Store {
        Store::new(cache.to_path_buf())
    }

    fn read(dir: &Path, path: &str) -> String {
        fs::read_to_string(dir.join(path)).unwrap()
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn staging_left(cache: &Path) -> Vec<String> {
        fs::read_dir(cache)
            .map(|it| {
                it.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.starts_with("staging-"))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A cache holding `commit(1)` with the sound files, checked at `NOW`.
    fn first_copy(fake: &FakeHttp, cache: &Path) -> Synced {
        fake.set(repo(&commit(1), &sound()));
        syncer(fake, cache).resolve(NOW, Instant::now()).unwrap()
    }

    #[test]
    fn the_first_call_fetches_and_uses_the_files() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::from_owned(repo(&commit(1), &sound()));
        let got = syncer(&fake, t.path())
            .resolve(NOW, Instant::now())
            .unwrap();
        assert!(got.warnings.is_empty(), "{:?}", got.warnings);
        assert_eq!(read(&got.dir, "packs/demo/terms.csv"), TERMS);
        assert!(got.dir.join("readers/x/terms.csv").is_file());
        assert!(
            !got.dir.join("README.md").exists(),
            "only the lists are copied"
        );
        assert_eq!(verify_config(&got.dir), Vec::<String>::new());
        assert_eq!(fake.count(RAW), 5);
        let cur = store(t.path()).current().unwrap();
        assert_eq!(cur.commit, commit(1));
        assert_eq!(cur.dir, got.dir);
        assert_eq!((cur.fetched_at, cur.checked_at), (NOW, NOW));
    }

    #[test]
    fn an_unchanged_main_fetches_no_files() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        let first = first_copy(&fake, t.path());
        let mut s = syncer(&fake, t.path());
        let before = fake.requests();
        let again = s.resolve(NOW + 60, Instant::now()).unwrap();
        assert_eq!(fake.requests(), before + 1, "only the head is asked for");
        assert_eq!(fake.count(RAW), 5);
        assert_eq!(again, first);
        // Two hours later the confirmation is written down.
        s.resolve(NOW + 7200, Instant::now()).unwrap();
        let cur = store(t.path()).current().unwrap();
        assert_eq!((cur.fetched_at, cur.checked_at), (NOW, NOW + 7200));
    }

    #[test]
    fn a_new_commit_is_used_on_the_next_call() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        let first = first_copy(&fake, t.path());
        let new_terms = "term,regex,gloss,action\nfleet,,every tool,replace\n";
        fake.set(repo(
            &commit(2),
            &with(sound(), "packs/demo/terms.csv", new_terms),
        ));
        let before = fake.count(RAW);
        let got = syncer(&fake, t.path())
            .resolve(NOW + 60, Instant::now())
            .unwrap();
        assert!(got.warnings.is_empty(), "{:?}", got.warnings);
        assert_eq!(fake.count(RAW), before + 1, "only the changed file");
        assert!(fake
            .urls
            .borrow()
            .last()
            .unwrap()
            .contains("packs%2Fdemo%2Fterms.csv"));
        assert_ne!(got.dir, first.dir);
        assert_eq!(read(&got.dir, "packs/demo/terms.csv"), new_terms);
        assert_eq!(
            read(&got.dir, "config.toml"),
            read(&first.dir, "config.toml")
        );
        assert!(got.dir.join("readers/x/pack.toml").is_file());
        assert!(got.dir.join("readers/x/terms.csv").is_file());
        assert_eq!(store(t.path()).current().unwrap().commit, commit(2));
    }

    #[test]
    fn a_file_removed_upstream_disappears_from_the_copy() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        first_copy(&fake, t.path());
        let gone = without(
            without(sound(), "readers/x/pack.toml"),
            "readers/x/terms.csv",
        );
        fake.set(repo(&commit(2), &gone));
        let got = syncer(&fake, t.path())
            .resolve(NOW + 60, Instant::now())
            .unwrap();
        assert!(got.warnings.is_empty(), "{:?}", got.warnings);
        assert!(!got.dir.join("readers/x/pack.toml").exists());
        assert!(!got.dir.join("readers/x/terms.csv").exists());
        assert!(got.dir.join("packs/demo/terms.csv").is_file());
    }

    #[test]
    fn unreachable_with_a_copy_gives_the_dated_warning() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        let first = first_copy(&fake, t.path());
        fake.set(vec![(
            "/repository/branches/main".to_string(),
            Err("no connection".to_string()),
        )]);
        let got = syncer(&fake, t.path())
            .resolve(NOW + 2 * DAY, Instant::now())
            .unwrap();
        assert_eq!(got.warnings, vec![UNREACHABLE.to_string()]);
        assert_eq!(got.dir, first.dir);
    }

    #[test]
    fn a_missing_curl_is_named_in_the_warning() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        first_copy(&fake, t.path());
        fake.set(vec![(
            "/repository/branches/main".to_string(),
            Err(CURL_NOT_FOUND.to_string()),
        )]);
        let got = syncer(&fake, t.path())
            .resolve(NOW + DAY, Instant::now())
            .unwrap();
        assert_eq!(
            got.warnings,
            vec!["word lists from 2026-11-12 (GitLab not reachable, curl not found)".to_string()]
        );
        let t = TempDir::new().unwrap();
        let e = syncer(&fake, t.path())
            .resolve(NOW, Instant::now())
            .unwrap_err();
        assert!(e.0.contains("curl not found"), "{}", e.0);
    }

    #[test]
    fn unreachable_without_a_copy_is_an_error_that_names_import() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![(
            "/repository/branches/main",
            Err("no connection".to_string()),
        )]);
        let e = syncer(&fake, t.path())
            .resolve(NOW, Instant::now())
            .unwrap_err();
        assert!(
            e.0.starts_with("no word lists yet and GitLab is not reachable; "),
            "{}",
            e.0
        );
        assert!(
            e.0.contains("try again when GitLab can be reached"),
            "{}",
            e.0
        );
        assert!(e.0.contains("silverplate packs import"), "{}", e.0);
    }

    #[test]
    fn a_refused_token_is_an_error_even_with_a_copy() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        first_copy(&fake, t.path());
        let echo = format!(r#"{{"message":"401 Unauthorized: {TOKEN}"}}"#);
        for code in [401, 403, 404] {
            fake.set(vec![(
                "/repository/branches/main".to_string(),
                status(code, &echo),
            )]);
            let mut s = syncer(&fake, t.path());
            let at = Instant::now();
            let e = s.resolve(NOW + 60, at).unwrap_err();
            if code == 404 {
                for part in [
                    "may not exist at SILVERPLATE_PACKS_URL",
                    "cannot read it",
                    "check SILVERPLATE_PACKS_URL and the token",
                ] {
                    assert!(e.0.contains(part), "{}", e.0);
                }
                assert!(!e.0.contains("refused"), "{}", e.0);
            } else {
                assert_eq!(
                    e.0,
                    format!("GitLab refused the packs token (status {code}); ask for a new one")
                );
            }
            assert!(!e.0.contains(TOKEN), "{}", e.0);
            assert!(!e.0.contains("Unauthorized"), "{}", e.0);
            // With no `recheck_ok` (the CLI, MCP) the next call asks again.
            let before = fake.requests();
            assert!(s.resolve(NOW + 61, at).is_err());
            assert_eq!(fake.requests(), before + 1);
        }
    }

    #[test]
    fn a_midway_failure_leaves_the_old_copy_whole() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        let first = first_copy(&fake, t.path());
        let changed: Vec<(String, String)> = sound()
            .into_iter()
            .map(|(p, b)| (p, format!("{b}\n")))
            .collect();
        fake.set(repo(&commit(2), &changed));
        fake.on_nth(RAW, 3, status(500, ""));
        let got = syncer(&fake, t.path())
            .resolve(NOW + 60, Instant::now())
            .unwrap();
        assert_eq!(got.warnings, vec![UNREACHABLE.to_string()]);
        assert_eq!(got.dir, first.dir);
        let cur = store(t.path()).current().unwrap();
        assert_eq!(cur.commit, commit(1));
        assert_eq!(staging_left(t.path()), Vec::<String>::new());
        assert!(!t.path().join("snapshots").join(commit(2)).exists());
        for (p, b) in sound().iter().filter(|(p, _)| p != "README.md") {
            assert_eq!(&read(&cur.dir, p), b, "{p}");
        }
    }

    #[test]
    fn a_broken_new_commit_is_held_back_with_a_warning() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        let first = first_copy(&fake, t.path());
        let broken = with(
            sound(),
            "readers/x/pack.toml",
            "name = \"x\"\nlists = [\"terms.csv\"]\naudience = \"boss\"\n",
        );
        fake.set(repo(&commit(2), &broken));
        let got = syncer(&fake, t.path())
            .resolve(NOW + DAY, Instant::now())
            .unwrap();
        assert_eq!(
            got.warnings,
            vec![format!(
                "the newest word lists (commit {}) do not load: {}: \
                 audience must be management or engineer; using the copy from 2026-11-12",
                &commit(2)[..8],
                native("readers/x/pack.toml")
            )]
        );
        assert_eq!(got.dir, first.dir);
        assert_eq!(store(t.path()).current().unwrap().commit, commit(1));
        assert_eq!(staging_left(t.path()), Vec::<String>::new());
        assert!(!t.path().join("snapshots").join(commit(2)).exists());
        // With no earlier copy there is nothing to fall back on.
        let t2 = TempDir::new().unwrap();
        let e = syncer(&fake, t2.path())
            .resolve(NOW, Instant::now())
            .unwrap_err();
        assert!(e.0.contains("do not load"), "{}", e.0);
        assert!(e.0.contains(&native("readers/x/pack.toml")), "{}", e.0);
        assert!(store(t2.path()).current().is_none());
        assert_eq!(staging_left(t2.path()), Vec::<String>::new());
    }

    #[test]
    fn a_newest_copy_with_a_broken_named_pack_is_refused() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        let first = first_copy(&fake, t.path());
        let broken = with(
            with(
                sound(),
                "config.toml",
                "default_packs = [\"packs/demo\"]\nnamed_packs = [\"packs/story\"]\n",
            ),
            "packs/story/pack.toml",
            "name = \"story\"\nlists = [\"missing.csv\"]\n",
        );
        fake.set(repo(&commit(2), &broken));
        let got = syncer(&fake, t.path())
            .resolve(NOW + DAY, Instant::now())
            .unwrap();
        assert_eq!(got.warnings.len(), 1, "{:?}", got.warnings);
        assert!(
            got.warnings[0].contains("missing.csv"),
            "{:?}",
            got.warnings
        );
        assert_eq!(got.dir, first.dir);
        assert_eq!(store(t.path()).current().unwrap().commit, commit(1));
    }

    #[test]
    fn a_new_commit_naming_a_path_outside_its_folder_is_held_back() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        let first = first_copy(&fake, t.path());
        // `packs/demo/../x` is `packs/x`, a file in the copy, so the folder loads.
        let climbing = with(
            with(
                sound(),
                "packs/demo/pack.toml",
                "name = \"demo\"\nlists = [\"terms.csv\"]\nguide = \"../x\"\n",
            ),
            "packs/x",
            "a guide\n",
        );
        fake.set(repo(&commit(2), &climbing));
        let got = syncer(&fake, t.path())
            .resolve(NOW + DAY, Instant::now())
            .unwrap();
        assert_eq!(got.warnings.len(), 1, "{:?}", got.warnings);
        let w = &got.warnings[0];
        assert!(
            w.starts_with(&format!(
                "the newest word lists (commit {}) do not load: {}: `guide`",
                &commit(2)[..8],
                native("packs/demo/pack.toml")
            )),
            "{w}"
        );
        assert!(w.ends_with("; using the copy from 2026-11-12"), "{w}");
        assert_eq!(got.dir, first.dir);
        assert_eq!(store(t.path()).current().unwrap().commit, commit(1));
        assert_eq!(staging_left(t.path()), Vec::<String>::new());
        // With no earlier copy it is an error.
        let t2 = TempDir::new().unwrap();
        let e = syncer(&fake, t2.path())
            .resolve(NOW, Instant::now())
            .unwrap_err();
        assert!(e.0.contains(&native("packs/demo/pack.toml: `guide`")), "{}", e.0);
        assert!(store(t2.path()).current().is_none());
    }

    #[test]
    fn a_problem_text_never_carries_the_token() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        first_copy(&fake, t.path());
        // The problem names the missing list, whose name is the token.
        let broken = with(
            sound(),
            "readers/x/pack.toml",
            &format!("name = \"x\"\nlists = [\"{TOKEN}.csv\"]\naudience = \"engineer\"\n"),
        );
        fake.set(repo(&commit(2), &broken));
        let got = syncer(&fake, t.path())
            .resolve(NOW, Instant::now())
            .unwrap();
        assert_eq!(got.warnings.len(), 1);
        assert!(!got.warnings[0].contains(TOKEN), "{}", got.warnings[0]);
        assert!(
            got.warnings[0].contains(&native("readers/x/****.csv")),
            "{}",
            got.warnings[0]
        );
        // A TOML error quotes the file below its first line; the warning keeps one line.
        let broken = with(
            sound(),
            "readers/x/pack.toml",
            &format!("name = \"x\"\nlists = [\"terms.csv\"]\naudience = {TOKEN}\n"),
        );
        fake.set(repo(&commit(3), &broken));
        let got = syncer(&fake, t.path())
            .resolve(NOW, Instant::now())
            .unwrap();
        assert!(!got.warnings[0].contains('\n'), "{}", got.warnings[0]);
        assert!(!got.warnings[0].contains(TOKEN), "{}", got.warnings[0]);
        assert!(
            got.warnings[0].contains(&native("readers/x/pack.toml: TOML parse error at line 3")),
            "{}",
            got.warnings[0]
        );
    }

    #[test]
    fn a_tree_path_that_climbs_out_is_refused() {
        for bad in [
            // Anywhere in the tree.
            "../evil",
            "/abs",
            "",
            "docs/../../x",
            // In the lists: also Windows separators, drives, device names, odd ends.
            "packs/../../x",
            "packs/a\\..\\..\\x",
            "packs//x",
            "readers/./x/pack.toml",
            "packs/demo/a:b.csv",
            "packs/demo/tab\there.csv",
            "packs/demo/CON",
            "packs/demo/con.csv",
            "readers/x/Nul.txt",
            "packs/aux/pack.toml",
            "packs/demo/COM1",
            "packs/demo/lpt9.tar.gz",
            "packs/demo/x.",
            "packs/demo/x ",
        ] {
            let t = TempDir::new().unwrap();
            let cache = t.path().join("cache");
            let fake = FakeHttp::from_owned(repo(&commit(1), &with(sound(), bad, "boom")));
            let e = syncer(&fake, &cache)
                .resolve(NOW, Instant::now())
                .unwrap_err();
            assert_eq!(e.0, "refused a file path from GitLab", "{bad:?}");
            assert_eq!(fake.count(RAW), 0, "{bad:?}: nothing is fetched");
            // The persistent writer lock is the only file created.
            assert_eq!(files_under(t.path()), vec![cache.join("CACHE.lock")], "{bad:?}");
            assert!(store(&cache).current().is_none(), "{bad:?}");
        }
    }

    fn files_under(dir: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                found.extend(files_under(&path));
            } else {
                found.push(path);
            }
        }
        found
    }

    #[test]
    fn an_html_answer_is_unreachable_not_a_commit() {
        let html = "<html><body>Sign in to the guest network</body></html>";
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        let first = first_copy(&fake, t.path());
        // A portal page instead of the head.
        fake.set(vec![("/repository/branches/main".to_string(), ok(html))]);
        let got = syncer(&fake, t.path())
            .resolve(NOW + 60, Instant::now())
            .unwrap();
        assert_eq!(got.warnings, vec![UNREACHABLE.to_string()]);
        assert_eq!(got.dir, first.dir);
        // A portal page instead of a file, mid-sync.
        let config = "# new\ndefault_packs = [\"packs/demo\"]\n";
        fake.set(repo(&commit(2), &with(sound(), "config.toml", config)));
        fake.on_nth("/files/config.toml/raw", 1, ok(html));
        let got = syncer(&fake, t.path())
            .resolve(NOW + 60, Instant::now())
            .unwrap();
        assert_eq!(got.warnings, vec![UNREACHABLE.to_string()]);
        assert_eq!(store(t.path()).current().unwrap().commit, commit(1));
        assert_ne!(read(&first.dir, "config.toml"), html);
        assert_eq!(staging_left(t.path()), Vec::<String>::new());
        // With no copy it is the "not reachable" error, never a branch id.
        fake.set(vec![("/repository/branches/main".to_string(), ok(html))]);
        let t2 = TempDir::new().unwrap();
        let e = syncer(&fake, t2.path())
            .resolve(NOW, Instant::now())
            .unwrap_err();
        assert!(
            e.0.starts_with("no word lists yet and GitLab is not reachable"),
            "{}",
            e.0
        );
    }

    #[test]
    fn copy_only_mode_uses_the_copy_with_its_warning_and_never_asks_gitlab() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        let first = first_copy(&fake, t.path());
        let before = fake.requests();
        let got = copy_only(&store(t.path())).unwrap();
        assert_eq!(fake.requests(), before);
        assert_eq!(got.dir, first.dir);
        assert_eq!(
            got.warnings,
            vec![
                "word lists from 2026-11-12 (copy imported by hand; GitLab is not used on this PC)"
                    .to_string(),
                "word-list source unknown (legacy copy); import a new source-bound export".to_string()
            ]
        );
        let empty = TempDir::new().unwrap();
        let e = copy_only(&store(empty.path())).unwrap_err();
        assert!(e.0.contains("silverplate packs import"), "{}", e.0);
    }

    #[test]
    fn after_a_failure_the_next_calls_do_not_ask_again_for_thirty_seconds() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        first_copy(&fake, t.path());
        fake.set(vec![(
            "/repository/branches/main".to_string(),
            Err("no connection".to_string()),
        )]);
        let mut s = syncer(&fake, t.path());
        let t1 = Instant::now();
        let failed = s.resolve(NOW, t1).unwrap();
        assert_eq!(failed.warnings, vec![UNREACHABLE.to_string()]);
        let asked = fake.requests();
        for later in [1, 10, 29] {
            assert_eq!(s.resolve(NOW + later, t1 + secs(later)).unwrap(), failed);
            assert_eq!(fake.requests(), asked, "+{later} s");
        }
        assert_eq!(s.resolve(NOW + 31, t1 + secs(31)).unwrap(), failed);
        assert_eq!(fake.requests(), asked + 1, "asks again after 30 s");
    }

    #[test]
    fn with_recheck_ok_the_editor_asks_once_in_five_seconds() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::from_owned(repo(&commit(1), &sound()));
        let mut s = syncer_with(&fake, t.path(), secs(5));
        let t0 = Instant::now();
        let first = s.resolve(NOW, t0).unwrap();
        let asked = fake.requests();
        fake.set(repo(
            &commit(2),
            &with(
                sound(),
                "packs/demo/terms.csv",
                "term,regex,gloss,action\nfleet,,x,replace\n",
            ),
        ));
        for later in [1, 4] {
            assert_eq!(s.resolve(NOW + later, t0 + secs(later)).unwrap(), first);
            assert_eq!(fake.requests(), asked, "+{later} s");
        }
        let got = s.resolve(NOW + 5, t0 + secs(5)).unwrap();
        assert!(fake.requests() > asked, "asks again after 5 s");
        assert_ne!(got.dir, first.dir);
        assert_eq!(store(t.path()).current().unwrap().commit, commit(2));
    }

    #[test]
    fn a_repo_over_the_limits_is_an_error_not_an_outage() {
        // With no copy there is nothing to hold to: an error, never "not reachable".
        let mut many = sound();
        for i in 0..501 {
            many.push((format!("packs/many/f{i}.csv"), format!("row {i}\n")));
        }
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::from_owned(repo(&commit(2), &many));
        let e = syncer(&fake, t.path())
            .resolve(NOW, Instant::now())
            .unwrap_err();
        assert!(e.0.contains("500 files"), "{}", e.0);
        assert!(!e.0.contains("not reachable"), "{}", e.0);
        assert_eq!(fake.count(RAW), 0, "nothing is fetched");
        let big = "x".repeat(2 * 1024 * 1024 + 1);
        fake.set(repo(&commit(3), &with(sound(), "packs/demo/big.csv", &big)));
        let e = syncer(&fake, t.path())
            .resolve(NOW, Instant::now())
            .unwrap_err();
        assert!(e.0.contains("2 MiB"), "{}", e.0);
        assert!(e.0.contains("packs/demo/big.csv"), "{}", e.0);
        fake.set(repo(&commit(4), &with(sound(), "packs/demo/big.csv", "x")));
        fake.on_nth(
            "/files/packs%2Fdemo%2Fbig.csv/raw",
            1,
            Err(TOO_BIG.to_string()),
        );
        let e = syncer(&fake, t.path())
            .resolve(NOW, Instant::now())
            .unwrap_err();
        assert!(e.0.contains("packs/demo/big.csv"), "{}", e.0);
        assert!(!e.0.contains("not reachable"), "{}", e.0);
        assert!(store(t.path()).current().is_none());
        assert_eq!(staging_left(t.path()), Vec::<String>::new());
    }

    #[test]
    fn sync_now_reports_what_it_did_and_ignores_the_throttle() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::from_owned(repo(&commit(1), &sound()));
        let mut s = syncer_with(&fake, t.path(), secs(3600));
        let t0 = Instant::now();
        s.resolve(NOW, t0).unwrap();
        let before = fake.requests();
        match s.sync_now(NOW + 60).unwrap() {
            Outcome::Unchanged(c) => assert_eq!(c.commit, commit(1)),
            o => panic!("{o:?}"),
        }
        assert_eq!(fake.requests(), before + 1, "no throttle");
        fake.set(repo(
            &commit(2),
            &with(
                sound(),
                "packs/demo/terms.csv",
                "term,regex,gloss,action\nfleet,,x,replace\n",
            ),
        ));
        match s.sync_now(NOW + 120).unwrap() {
            Outcome::Updated(c, changed) => {
                assert_eq!(c.commit, commit(2));
                assert_eq!((c.fetched_at, c.checked_at), (NOW + 120, NOW + 120));
                assert_eq!(changed, 1);
            }
            o => panic!("{o:?}"),
        }
        fake.set(repo(
            &commit(3),
            &with(sound(), "readers/x/pack.toml", "name = \"x\"\nlists = []\n"),
        ));
        match s.sync_now(NOW + 180).unwrap() {
            Outcome::HeldBack(c, warning) => {
                assert_eq!(c.commit, commit(2));
                assert!(warning.contains("do not load"), "{warning}");
            }
            o => panic!("{o:?}"),
        }
        fake.set(vec![(
            "/repository/branches/main".to_string(),
            Err("no connection".to_string()),
        )]);
        match s.sync_now(NOW + 240).unwrap() {
            Outcome::Offline(c, warning) => {
                assert_eq!(c.commit, commit(2));
                assert_eq!(warning, UNREACHABLE);
            }
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn updated_counts_the_files_fetched_and_removed() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::from_owned(repo(&commit(1), &sound()));
        let mut s = syncer(&fake, t.path());
        match s.sync_now(NOW).unwrap() {
            Outcome::Updated(_, changed) => assert_eq!(changed, 5, "all fetched"),
            o => panic!("{o:?}"),
        }
        let changed = with(
            without(
                without(sound(), "readers/x/pack.toml"),
                "readers/x/terms.csv",
            ),
            "packs/demo/terms.csv",
            "term,regex,gloss,action\nfleet,,x,replace\n",
        );
        fake.set(repo(&commit(2), &changed));
        match s.sync_now(NOW + 60).unwrap() {
            Outcome::Updated(c, changed) => {
                assert_eq!(c.commit, commit(2));
                assert_eq!(changed, 3, "one fetched, two removed");
            }
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn a_repo_over_the_limits_with_a_copy_is_held_back() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        let first = first_copy(&fake, t.path());
        let held = |n: u8, reason: &str| {
            format!(
                "the newest word lists (commit {}) were held back: {reason}; \
                 using the copy from 2026-11-12",
                &commit(n)[..8]
            )
        };
        let mut many = sound();
        for i in 0..501 {
            many.push((format!("packs/many/f{i}.csv"), format!("row {i}\n")));
        }
        fake.set(repo(&commit(2), &many));
        let before = fake.count(RAW);
        let got = syncer(&fake, t.path())
            .resolve(NOW, Instant::now())
            .unwrap();
        assert_eq!(
            got.warnings,
            vec![held(
                2,
                "the packs repo has 506 list files, over the limit of 500 files"
            )]
        );
        assert_eq!(got.dir, first.dir);
        assert_eq!(fake.count(RAW), before, "nothing is fetched");
        let too_big = "packs/demo/big.csv in the packs repo is larger than 2 MiB, \
                       the limit for one file";
        let big = "x".repeat(2 * 1024 * 1024 + 1);
        fake.set(repo(&commit(3), &with(sound(), "packs/demo/big.csv", &big)));
        let got = syncer(&fake, t.path())
            .resolve(NOW, Instant::now())
            .unwrap();
        assert_eq!(got.warnings, vec![held(3, too_big)]);
        // curl's --max-filesize stops the same file before it is read.
        fake.set(repo(&commit(4), &with(sound(), "packs/demo/big.csv", "x")));
        fake.on_nth(
            "/files/packs%2Fdemo%2Fbig.csv/raw",
            1,
            Err(TOO_BIG.to_string()),
        );
        let got = syncer(&fake, t.path())
            .resolve(NOW, Instant::now())
            .unwrap();
        assert_eq!(got.warnings, vec![held(4, too_big)]);
        assert_eq!(got.dir, first.dir);
        assert_eq!(store(t.path()).current().unwrap().commit, commit(1));
        assert_eq!(staging_left(t.path()), Vec::<String>::new());
    }

    #[test]
    fn a_refused_path_with_a_copy_is_held_back_and_writes_nothing() {
        let t = TempDir::new().unwrap();
        let cache = t.path().join("cache");
        let fake = FakeHttp::new(vec![]);
        let first = first_copy(&fake, &cache);
        let before = files_under(t.path());
        let raw = fake.count(RAW);
        fake.set(repo(&commit(2), &with(sound(), "packs/../../x", "boom")));
        let got = syncer(&fake, &cache)
            .resolve(NOW + DAY, Instant::now())
            .unwrap();
        assert_eq!(
            got.warnings,
            vec![format!(
                "the newest word lists (commit {}) were held back: refused a file path \
                 from GitLab; using the copy from 2026-11-12",
                &commit(2)[..8]
            )]
        );
        assert_eq!(got.dir, first.dir);
        assert_eq!(fake.count(RAW), raw);
        assert_eq!(files_under(t.path()), before, "nothing written");
    }

    #[test]
    fn odd_names_outside_the_lists_do_not_block_a_sync() {
        let t = TempDir::new().unwrap();
        let mut files = sound();
        for odd in [
            "docs/notes 10:30.md",
            "docs/a\\b.md",
            "docs/CON.md",
            "docs/trailing.",
            "docs/tab\tname.md",
            "docs/./x.md",
        ] {
            files.push((odd.to_string(), "x".to_string()));
        }
        let fake = FakeHttp::from_owned(repo(&commit(1), &files));
        let got = syncer(&fake, t.path())
            .resolve(NOW, Instant::now())
            .unwrap();
        assert!(got.warnings.is_empty(), "{:?}", got.warnings);
        assert_eq!(store(t.path()).current().unwrap().commit, commit(1));
        assert!(!got.dir.join("docs").exists());
    }

    #[test]
    fn a_refused_token_is_replayed_for_recheck_ok_and_never_uses_the_copy() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        first_copy(&fake, t.path());
        let echo = format!(r#"{{"message":"401 Unauthorized: {TOKEN}"}}"#);
        fake.set(vec![(
            "/repository/branches/main".to_string(),
            status(401, &echo),
        )]);
        let mut s = syncer_with(&fake, t.path(), secs(5));
        let t0 = Instant::now();
        let e = s.resolve(NOW, t0).unwrap_err();
        assert_eq!(
            e.0,
            "GitLab refused the packs token (status 401); ask for a new one"
        );
        let asked = fake.requests();
        for later in [1, 4] {
            assert_eq!(s.resolve(NOW + later, t0 + secs(later)).unwrap_err(), e);
            assert_eq!(fake.requests(), asked, "+{later} s");
        }
        assert_eq!(s.resolve(NOW + 5, t0 + secs(5)).unwrap_err(), e);
        assert_eq!(fake.requests(), asked + 1, "asks again after 5 s");
    }

    #[test]
    fn errors_are_replayed_by_the_throttle() {
        // GitLab answered, the lists cannot be used: replayed for `recheck_ok`.
        let t = TempDir::new().unwrap();
        let broken = with(sound(), "readers/x/pack.toml", "name = \"x\"\nlists = []\n");
        let fake = FakeHttp::from_owned(repo(&commit(1), &broken));
        let mut s = syncer_with(&fake, t.path(), secs(5));
        let t0 = Instant::now();
        let e = s.resolve(NOW, t0).unwrap_err();
        let asked = fake.requests();
        assert_eq!(s.resolve(NOW + 4, t0 + secs(4)).unwrap_err(), e);
        assert_eq!(fake.requests(), asked);
        assert!(s.resolve(NOW + 5, t0 + secs(5)).is_err());
        assert!(fake.requests() > asked, "asks again after 5 s");
        // No copy and no GitLab: an outage, replayed for `recheck_failed`.
        fake.set(vec![(
            "/repository/branches/main".to_string(),
            Err("no connection".to_string()),
        )]);
        let t2 = TempDir::new().unwrap();
        let mut s = syncer_with(&fake, t2.path(), secs(5));
        let e = s.resolve(NOW, t0).unwrap_err();
        let asked = fake.requests();
        assert_eq!(s.resolve(NOW + 29, t0 + secs(29)).unwrap_err(), e);
        assert_eq!(fake.requests(), asked);
        assert!(s.resolve(NOW + 30, t0 + secs(30)).is_err());
        assert_eq!(fake.requests(), asked + 1);
    }

    #[test]
    fn a_held_back_commit_is_not_fetched_again() {
        let t = TempDir::new().unwrap();
        let fake = FakeHttp::new(vec![]);
        first_copy(&fake, t.path());
        let broken = |n: u8| {
            let reader = format!("name = \"x\"\nlists = [\"terms.csv\"]\naudience = \"boss{n}\"\n");
            repo(&commit(n), &with(sound(), "readers/x/pack.toml", &reader))
        };
        fake.set(broken(2));
        let mut s = syncer(&fake, t.path());
        let first = s.resolve(NOW, Instant::now()).unwrap();
        assert_eq!(first.warnings.len(), 1);
        let asked = fake.requests();
        let again = s.resolve(NOW + 60, Instant::now()).unwrap();
        assert_eq!(again, first);
        assert_eq!(fake.requests(), asked + 1, "only the head is asked for");
        // A new head is tried again.
        fake.set(broken(3));
        let trees = fake.count("/repository/tree");
        let third = s.resolve(NOW + 120, Instant::now()).unwrap();
        assert_eq!(fake.count("/repository/tree"), trees + 1);
        assert!(
            third.warnings[0].contains(&commit(3)[..8]),
            "{:?}",
            third.warnings
        );
    }
}
