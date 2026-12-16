//! The program file's identity, and whether a replacement of it is sound.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

const HANDOVER_VAR: &str = "SILVERPLATE_HANDOVER";
const STABLE_WAIT: Duration = Duration::from_millis(500);
const VERSION_LIMIT: Duration = Duration::from_secs(5);
const RETRY_GAP: Duration = Duration::from_secs(5);
const RECENT_SECS: u64 = 60;

/// (dev, ino, len, mtime seconds, mtime nanoseconds)
type FileId = (u64, u64, u64, i64, i64);

pub(crate) struct Program {
    path: PathBuf,
    id: Option<FileId>,
    /// The identity of a replacement that was checked and found unsound.
    rejected: std::cell::Cell<Option<FileId>>,
    wait: Duration,
    limit: Duration,
    /// The least time between two tries on one identity that could not run yet.
    gap: Duration,
    /// Tries that could not run the replacement `tries_of` yet, and when the last one was.
    tries_of: std::cell::Cell<Option<FileId>>,
    tries: std::cell::Cell<u32>,
    last_try: std::cell::Cell<Option<Instant>>,
}

/// What running `<path> --version` showed.
enum Verdict {
    Sound,
    /// It ran and is not a silverplate: never worth another try.
    Unsound,
    /// It could not run (spawn error, timeout): may work a moment later.
    Retry,
}

const MAX_TRIES: u32 = 3;

#[cfg(unix)]
fn read_id(path: &Path) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).ok()?;
    Some((m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec()))
}

#[cfg(not(unix))]
fn read_id(_path: &Path) -> Option<FileId> {
    None
}

impl Program {
    pub(crate) fn current() -> Program {
        let path = std::env::current_exe().unwrap_or_default();
        Program::at(path, STABLE_WAIT)
    }

    /// `wait` is the pause between the two identity reads.
    fn at(path: PathBuf, wait: Duration) -> Program {
        let id = read_id(&path);
        Program {
            path,
            id,
            rejected: std::cell::Cell::new(None), wait, limit: VERSION_LIMIT, gap: RETRY_GAP,
            tries_of: std::cell::Cell::new(None),
            tries: std::cell::Cell::new(0),
            last_try: std::cell::Cell::new(None),
        }
    }

    /// `Some(path)` only when the file now differs from the one read at start
    /// and the new file is sound.
    pub(crate) fn replacement(&self) -> Option<PathBuf> {
        self.check()
    }

    fn check(&self) -> Option<PathBuf> {
        let before = self.id?;
        let first = read_id(&self.path)?;
        if first == before || self.rejected.get() == Some(first) {
            return None;
        }
        let waiting = self.tries_of.get() == Some(first)
            && self.last_try.get().is_some_and(|t| t.elapsed() < self.gap);
        if waiting {
            return None;
        }
        std::thread::sleep(self.wait);
        if read_id(&self.path)? != first {
            return None;
        }
        match runs_as_silverplate(&self.path, self.limit) {
            Verdict::Sound => Some(self.path.clone()),
            Verdict::Unsound => {
                self.rejected.set(Some(first));
                None
            }
            Verdict::Retry => {
                let tries = if self.tries_of.get() == Some(first) { self.tries.get() + 1 } else { 1 };
                self.tries_of.set(Some(first));
                self.tries.set(tries);
                self.last_try.set(Some(Instant::now()));
                if tries >= MAX_TRIES {
                    self.rejected.set(Some(first));
                }
                None
            }
        }
    }
}

fn runs_as_silverplate(path: &Path, limit: Duration) -> Verdict {
    let Ok(mut child) = Command::new(path)
        .arg("--version")
        .env_remove(HANDOVER_VAR)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Verdict::Retry;
    };
    let Some(out) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Verdict::Retry;
    };
    // Read on a thread so a hung program cannot block past the limit.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::Read::read_to_end(&mut std::io::Read::take(out, 4096), &mut buf);
        let _ = tx.send(buf);
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < limit => {
                std::thread::sleep(Duration::from_millis(10))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Verdict::Retry;
            }
        }
    };
    if !status.success() {
        return Verdict::Unsound;
    }
    let left = limit.saturating_sub(start.elapsed());
    match rx.recv_timeout(left) {
        Ok(buf) if buf.starts_with(b"silverplate") => Verdict::Sound,
        Ok(_) => Verdict::Unsound,
        Err(_) => Verdict::Retry,
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Handover {
    pub(crate) v: u32,
    pub(crate) at: u64,
    pub(crate) initialized: bool,
    pub(crate) unread: String,
}

/// Reads and removes `SILVERPLATE_HANDOVER`; malformed or absent gives `None`.
pub(crate) fn take_handover() -> Option<Handover> {
    let raw = std::env::var(HANDOVER_VAR).ok();
    std::env::remove_var(HANDOVER_VAR);
    serde_json::from_str(&raw?).ok()
}

pub(crate) fn recently_swapped(h: Option<&Handover>, now: u64) -> bool {
    h.is_some_and(|h| now.saturating_sub(h.at) < RECENT_SECS)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Mutex;

    static ENV: Mutex<()> = Mutex::new(());
    const OK: &str = "#!/bin/sh\necho 'silverplate 0.1.0'\n";

    fn script(path: &Path, body: &str) {
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    const WAIT: Duration = Duration::from_millis(50);

    fn replaced(old: &str, new: &str) -> (tempfile::TempDir, Program) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("silverplate");
        script(&path, old);
        let program = Program::at(path.clone(), WAIT);
        let sibling = dir.path().join("silverplate.new");
        script(&sibling, new);
        std::fs::rename(&sibling, &path).unwrap();
        (dir, program)
    }

    #[test]
    fn production_wait_and_limit_are_fixed() {
        assert_eq!(STABLE_WAIT, Duration::from_millis(500));
        assert_eq!(VERSION_LIMIT, Duration::from_secs(5));
        assert_eq!(Program::at(PathBuf::new(), STABLE_WAIT).limit, VERSION_LIMIT);
    }

    #[test]
    fn an_unchanged_file_is_no_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("silverplate");
        script(&path, OK);
        assert_eq!(Program::at(path, WAIT).replacement(), None);
    }

    #[test]
    fn a_replaced_sound_file_is_a_replacement() {
        let (dir, program) = replaced(OK, OK);
        assert_eq!(program.replacement(), Some(dir.path().join("silverplate")));
    }

    #[test]
    fn a_replaced_file_that_exits_nonzero_is_no_replacement() {
        let (_dir, program) = replaced(OK, "#!/bin/sh\necho 'silverplate 0.1.0'\nexit 1\n");
        assert_eq!(program.replacement(), None);
    }

    #[test]
    fn a_rejected_file_is_checked_once() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        let path = dir.path().join("silverplate");
        script(&path, OK);
        let program = Program::at(path.clone(), WAIT);
        let sibling = dir.path().join("silverplate.new");
        script(&sibling, &format!("#!/bin/sh\necho run >> '{}'\necho other\n", log.display()));
        std::fs::rename(&sibling, &path).unwrap();
        assert_eq!(program.replacement(), None);
        assert_eq!(program.replacement(), None);
        assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 1);
    }

    #[test]
    fn a_file_that_does_not_print_silverplate_is_no_replacement() {
        let (_dir, program) = replaced(OK, "#!/bin/sh\necho other\n");
        assert_eq!(program.replacement(), None);
    }

    #[test]
    fn a_file_that_changes_during_the_wait_is_no_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("silverplate");
        script(&path, OK);
        let mut program = Program::at(path.clone(), Duration::from_millis(400));
        program.limit = VERSION_LIMIT;
        let first = dir.path().join("first");
        script(&first, OK);
        std::fs::rename(&first, &path).unwrap();
        let second = dir.path().join("second");
        script(&second, OK);
        let target = path.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            std::fs::rename(&second, &target).unwrap();
        });
        assert_eq!(program.replacement(), None);
        t.join().unwrap();
    }

    #[test]
    fn a_file_that_hangs_is_no_replacement_within_the_limit() {
        let (_dir, mut program) = replaced(OK, "#!/bin/sh\nexec sleep 30\n");
        program.limit = Duration::from_millis(300);
        let start = Instant::now();
        assert_eq!(program.replacement(), None);
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    /// A replacement that is not executable (yet): the check cannot spawn it.
    fn not_executable() -> (tempfile::TempDir, Program) {
        let (dir, mut program) = replaced(OK, OK);
        let path = dir.path().join("silverplate");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        program.gap = Duration::from_millis(200);
        (dir, program)
    }

    fn make_executable(dir: &tempfile::TempDir) {
        let path = dir.path().join("silverplate");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_file_that_could_not_run_yet_is_tried_again_after_the_gap() {
        let (dir, program) = not_executable();
        assert_eq!(program.replacement(), None);
        make_executable(&dir);
        // Inside the gap: one stat, no new try.
        assert_eq!(program.replacement(), None);
        std::thread::sleep(Duration::from_millis(250));
        assert_eq!(program.replacement(), Some(dir.path().join("silverplate")));
    }

    #[test]
    fn a_file_that_cannot_run_is_tried_at_most_three_times() {
        // Made executable after `n` failed tries: the third try may still win, a fourth never happens.
        for (n, wins) in [(2, true), (3, false)] {
            let (dir, program) = not_executable();
            for _ in 0..n {
                assert_eq!(program.replacement(), None);
                std::thread::sleep(Duration::from_millis(250));
            }
            make_executable(&dir);
            let expected = wins.then(|| dir.path().join("silverplate"));
            assert_eq!(program.replacement(), expected, "after {n} failed tries");
            std::thread::sleep(Duration::from_millis(250));
            assert_eq!(program.replacement(), expected, "later, after {n} failed tries");
        }
    }

    #[test]
    fn a_deleted_file_is_no_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("silverplate");
        script(&path, OK);
        let program = Program::at(path.clone(), WAIT);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(program.replacement(), None);
    }

    #[test]
    fn a_file_overwritten_in_place_is_a_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("silverplate");
        script(&path, OK);
        let program = Program::at(path.clone(), WAIT);
        script(&path, "#!/bin/sh\n# a longer program\necho 'silverplate 0.2.0'\n");
        assert_eq!(program.replacement(), Some(path));
    }

    #[test]
    fn hex_round_trips() {
        let bytes = [0xff, 0x00, 0x0a, 0x41];
        assert_eq!(hex(&bytes), "ff000a41");
        assert_eq!(unhex(&hex(&bytes)), Some(bytes.to_vec()));
        assert_eq!(unhex(""), Some(vec![]));
        assert_eq!(unhex("zz"), None);
        assert_eq!(unhex("abc"), None);
        assert_eq!(unhex("+f"), None);
        assert_eq!(unhex("-1"), None);
    }

    #[test]
    fn recently_swapped_within_sixty_seconds() {
        let h = |at| Handover { v: 1, at, initialized: true, unread: String::new() };
        assert!(recently_swapped(Some(&h(1000 - 59)), 1000));
        assert!(!recently_swapped(Some(&h(1000 - 61)), 1000));
        assert!(!recently_swapped(None, 1000));
    }

    #[test]
    fn take_handover_reads_and_removes_the_variable() {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var(HANDOVER_VAR);
        assert!(take_handover().is_none());
        std::env::set_var(HANDOVER_VAR, "not json");
        assert!(take_handover().is_none());
        assert!(std::env::var(HANDOVER_VAR).is_err());
        std::env::set_var(
            HANDOVER_VAR,
            r#"{"v":1,"at":42,"initialized":true,"unread":"0a"}"#,
        );
        let h = take_handover().unwrap();
        assert_eq!((h.v, h.at, h.initialized, h.unread.as_str()), (1, 42, true, "0a"));
        assert!(std::env::var(HANDOVER_VAR).is_err());
    }
}
