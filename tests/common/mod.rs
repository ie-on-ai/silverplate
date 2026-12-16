// Shared test helpers; each integration test binary uses only some of them.
#![allow(dead_code)]

pub mod fake_gitlab;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// `rel`, written with `/`, as this system prints a path: `\\` between parts on Windows.
pub fn native(rel: &str) -> String {
    rel.replace('/', std::path::MAIN_SEPARATOR_STR)
}

/// `base` joined with `rel` part by part, as silverplate joins a path a list file names, so
/// the printed path has one kind of separator on Windows too.
pub fn at(base: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(base.to_path_buf(), |path, part| path.join(part))
}

/// The Unix time in seconds.
pub fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// `YYYY-MM-DD` in UTC, as silverplate dates its copies (a copy of
/// `remote::config::format_date`, which a test binary cannot import).
pub fn format_date(epoch_secs: u64) -> String {
    let z = (epoch_secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// A temp copy of the test binary, so a test can replace the program file under a running server.
#[cfg(unix)]
pub struct TempProgram {
    dir: tempfile::TempDir,
    original: PathBuf,
}

#[cfg(unix)]
impl TempProgram {
    pub fn new(original: &str) -> TempProgram {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::copy(original, dir.path().join("silverplate")).unwrap();
        TempProgram {
            dir,
            original: PathBuf::from(original),
        }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.path().join("silverplate")
    }

    /// A new file with the same content, renamed over the program file (new inode).
    pub fn replace_with_copy(&self) {
        let sibling = self.dir.path().join("silverplate.new");
        std::fs::copy(&self.original, &sibling).unwrap();
        self.swap_in_when_ready(&sibling);
    }

    /// A new file that is not a silverplate, renamed over the program file.
    pub fn replace_with_broken(&self) {
        let sibling = self.dir.path().join("silverplate.new");
        write_script(&sibling, "#!/bin/sh\nexit 1\n");
        std::fs::rename(&sibling, self.path()).unwrap();
    }

    /// A new file that records its arguments in `marker`, then runs the real binary.
    /// (Waiting for it to run adds a `--version` line to the marker.)
    pub fn replace_with_marking_script(&self, marker: &std::path::Path) {
        let sibling = self.dir.path().join("silverplate.new");
        let body = format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\nexec '{}' \"$@\"\n",
            marker.display(),
            self.original.display()
        );
        write_script(&sibling, &body);
        self.swap_in_when_ready(&sibling);
    }

    /// Run the new file once before it becomes the program file. The first run of a file
    /// just written can take many seconds when the machine is busy with the other tests (it
    /// outlasts the server's 5 s `--version` limit), so a server would meet it unready.
    fn swap_in_when_ready(&self, sibling: &std::path::Path) {
        let start = std::time::Instant::now();
        loop {
            let ran = std::process::Command::new(sibling).arg("--version").output();
            if ran.is_ok_and(|o| o.status.success()) {
                break;
            }
            assert!(
                start.elapsed() < std::time::Duration::from_secs(30),
                "the new program file would not run within 30 seconds"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        std::fs::rename(sibling, self.path()).unwrap();
    }
}

#[cfg(unix)]
fn write_script(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Start `command`, trying again while Linux says "Text file busy": a program file just copied can
/// stay open for writing for a moment in a process another test is starting at the same time.
#[allow(dead_code)]
pub fn spawn_retrying(command: &mut std::process::Command) -> std::process::Child {
    let start = std::time::Instant::now();
    loop {
        match command.spawn() {
            Err(e)
                if e.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && start.elapsed() < std::time::Duration::from_secs(10) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            other => return other.unwrap(),
        }
    }
}
