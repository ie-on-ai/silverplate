//! The example config in `examples/`, run the way the README tells a newcomer to run it.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_silverplate");
const REPO: &str = env!("CARGO_MANIFEST_DIR");

/// The variables that switch the lists to the packs repo.
const PACKS_VARS: [&str; 5] = [
    "SILVERPLATE_PACKS_URL",
    "SILVERPLATE_PACKS_TOKEN",
    "SILVERPLATE_PACKS_OFFLINE",
    "SILVERPLATE_CACHE_DIR",
    "SILVERPLATE_CURL",
];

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

/// Runs `silverplate check <draft>` from the repository root, with a copy of `examples/config` as
/// the config folder (as the README's step 2 makes it), and returns the exit code and standard output.
fn check_example(draft: &str) -> (i32, String) {
    let home = TempDir::new().unwrap();
    copy_dir(
        &Path::new(REPO).join("examples/config"),
        &home.path().join("xdg/silverplate"),
    );
    let mut c = Command::new(BIN);
    for var in PACKS_VARS {
        c.env_remove(var);
    }
    let out = c
        .args(["check", draft])
        .current_dir(REPO)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("xdg"))
        .env("XDG_STATE_HOME", home.path().join("state"))
        .env("SILVERPLATE_RECORD", "0")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
    )
}

#[test]
fn example_rows_each_fire_once_and_keep_rows_stay_quiet() {
    // Each replace and explain row fires once; "Network bandwidth" (English line 6) and
    // "스펙트럼" (Korean line 6) are kept, so neither shows.
    let want = [
        (
            "examples/draft-en.md",
            "examples/draft-en.md:3: unexplained: MTBF → mean time between failures\n\
             examples/draft-en.md:8: replace: deep dive → detailed review\n\
             examples/draft-en.md:8: replace: bandwidth → time (we have no bandwidth → we have no time)\n\
             examples/draft-en.md:9: replace: touch base → talk briefly or meet\n",
        ),
        (
            "examples/draft-ko.md",
            "examples/draft-ko.md:3: replace: 금번 → 이번\n\
             examples/draft-ko.md:3: unexplained: MTBF → 평균 고장 간격\n\
             examples/draft-ko.md:6: replace: 스펙 → 사양\n\
             examples/draft-ko.md:8: markup: ** → 강조가 적용되지 않는다: 문장부호를 표시 밖으로 옮기거나(\"**정답**\"을), 표시 뒤를 띄우거나, _ 대신 *를 쓴다\n\
             examples/draft-ko.md:8: replace: 시건 → 잠금 (시건장치 → 잠금장치)\n",
        ),
    ];
    for (draft, output) in want {
        let (code, stdout) = check_example(draft);
        assert_eq!(stdout, output, "{draft}");
        assert_eq!(code, 1, "{draft}");
    }
}

/// The lines the README prints after `$ silverplate check <draft>`, up to the closing fence.
fn readme_output(readme: &str, draft: &str) -> Option<String> {
    let prompt = format!("$ silverplate check {draft}");
    let mut lines = readme.lines().skip_while(|l| *l != prompt);
    lines.next()?;
    let block: Vec<&str> = lines.take_while(|l| !l.starts_with("```")).collect();
    Some(block.iter().map(|l| format!("{l}\n")).collect())
}

#[test]
fn readme_shows_the_example_checks_as_they_print() {
    let readme = fs::read_to_string(Path::new(REPO).join("README.md")).unwrap();
    for draft in ["examples/draft-en.md", "examples/draft-ko.md"] {
        let shown = readme_output(&readme, draft)
            .unwrap_or_else(|| panic!("README.md has no `$ silverplate check {draft}` block"));
        assert_eq!(shown, check_example(draft).1, "README.md's output for {draft}");
    }
}
