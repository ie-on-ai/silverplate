use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use tempfile::TempDir;

mod common;

const BIN: &str = env!("CARGO_BIN_EXE_silverplate");
const DEMO_CSV: &str = "term,regex,gloss,action\n플릿,,전장비,replace\n커밋,,,explain\n";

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

/// A command with its config and home inside `dir`.
fn command(args: &[&str], dir: &Path) -> Command {
    let mut c = Command::new(BIN);
    without_packs_vars(&mut c)
        .args(args)
        .current_dir(dir)
        .env("XDG_CONFIG_HOME", dir.join("xdg"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("HOME", dir);
    c
}

fn run(args: &[&str], dir: &Path, stdin: Option<&str>) -> Output {
    output(command(args, dir), stdin)
}

/// Runs `c` with `stdin` (or none) and collects its output.
fn output(mut c: Command, stdin: Option<&str>) -> Output {
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    match stdin {
        None => {
            c.stdin(Stdio::null());
            c.output().unwrap()
        }
        Some(text) => {
            c.stdin(Stdio::piped());
            let mut child = c.spawn().unwrap();
            // A program that stops before reading its input closes the pipe; its exit code
            // and output are what the test checks.
            let _ = child.stdin.take().unwrap().write_all(text.as_bytes());
            child.wait_with_output().unwrap()
        }
    }
}

fn out(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn err(o: &Output) -> String {
    String::from_utf8(o.stderr.clone()).unwrap()
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap()
}

/// Writes `xdg/silverplate/config.toml` and the `demo` pack under `dir`.
fn config_with_demo_pack(dir: &Path) {
    let cfg = dir.join("xdg").join("silverplate");
    fs::create_dir_all(common::at(&cfg, "packs/demo")).unwrap();
    fs::write(
        cfg.join("config.toml"),
        "default_packs = [\"packs/demo\"]\n",
    )
    .unwrap();
    fs::write(
        common::at(&cfg, "packs/demo/pack.toml"),
        "name = \"demo\"\nlists = [\"terms.csv\"]\ngreeting = \"hello!\"\nfarewell = \"bye!\"\n",
    )
    .unwrap();
    fs::write(common::at(&cfg, "packs/demo/terms.csv"), DEMO_CSV).unwrap();
}

/// One CSV field, quoted when it holds a comma, a quote or a newline.
fn csv_field(f: &str) -> String {
    if f.contains([',', '"', '\n']) {
        format!("\"{}\"", f.replace('"', "\"\""))
    } else {
        f.to_string()
    }
}

/// Writes a pack folder with `pack.toml` and `terms.csv` from rows of (term, regex, gloss, action).
fn write_pack(cfg: &Path, id: &str, toml_extra: &str, rows: &[[&str; 4]]) {
    let dir = cfg.join(id);
    fs::create_dir_all(&dir).unwrap();
    let name = id.rsplit('/').next().unwrap();
    fs::write(
        dir.join("pack.toml"),
        format!("name = \"{name}\"\nlists = [\"terms.csv\"]\n{toml_extra}"),
    )
    .unwrap();
    let mut csv = String::from("term,regex,gloss,action\n");
    for row in rows {
        let line: Vec<String> = row.iter().map(|f| csv_field(f)).collect();
        csv.push_str(&line.join(","));
        csv.push('\n');
    }
    fs::write(dir.join("terms.csv"), csv).unwrap();
}

/// Default packs `demo` (Korean) and `en`; named packs `public` and `engineering` (registers).
fn config_with_registers(dir: &Path) {
    let cfg = dir.join("xdg").join("silverplate");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(
        cfg.join("config.toml"),
        "default_packs = [\"packs/demo\", \"packs/en\"]\nnamed_packs = [\"packs/public\", \"packs/engineering\"]\n",
    )
    .unwrap();
    write_pack(
        &cfg,
        "packs/demo",
        "language = \"ko\"\n",
        &[["플릿", "", "전장비", "replace"], ["Validation", "", "검증", "replace"]],
    );
    write_pack(&cfg, "packs/en", "language = \"en\"\n", &[["utilize", "", "use", "replace"]]);
    write_pack(
        &cfg,
        "packs/public",
        "register = true\nlanguage = \"ko\"\n",
        &[
            ["명령 (~십시오)", "[가-힣]+십시오(?![.!]?[”\"’'」』])", "", "replace"],
            ["본인", "본인(?:의|이|은|도)?(?![가-힣])", "", "replace"],
            ["여러분", "여러분(?:의|은|이|도|께|에게|께서)?(?![가-힣])", "", "replace"],
            ["인용 블록", "^>.*", "", "keep"],
        ],
    );
    write_pack(
        &cfg,
        "packs/engineering",
        "register = true\nlanguage = \"ko\"\n",
        &[["합니다체 종결", "[가-힣]*(?:합|습|입)니다(?=[.!?](?:\\s|$))", "", "replace"]],
    );
}

/// `config_with_demo_pack` whose pack has the guide "G", plus the pack `story` chosen
/// by name ("Story guide") with the guide text `story`.
fn config_with_guides(dir: &Path, story: &str) {
    config_with_demo_pack(dir);
    let cfg = dir.join("xdg").join("silverplate");
    fs::write(
        cfg.join("config.toml"),
        "default_packs = [\"packs/demo\"]\nnamed_packs = [\"packs/story\"]\n",
    )
    .unwrap();
    fs::write(
        common::at(&cfg, "packs/demo/pack.toml"),
        "name = \"demo\"\nlists = [\"terms.csv\"]\nguide = \"guide.md\"\n",
    )
    .unwrap();
    fs::write(common::at(&cfg, "packs/demo/guide.md"), "G").unwrap();
    fs::create_dir_all(common::at(&cfg, "packs/story")).unwrap();
    fs::write(
        common::at(&cfg, "packs/story/pack.toml"),
        "name = \"story\"\ndisplay_name = \"Story guide\"\nlists = []\nguide = \"guide.md\"\n",
    )
    .unwrap();
    fs::write(common::at(&cfg, "packs/story/guide.md"), story).unwrap();
}

const STORY_HEADING: &str = "## Guide for this document: Story guide (`story`)";

#[test]
fn runtime_match_failure_discards_all_cli_findings() {
    let t = TempDir::new().unwrap();
    config_with_demo_pack(t.path());
    fs::write(common::at(t.path(), "xdg/silverplate/packs/demo/terms.csv"),
        "term,regex,gloss,action\nprobe,^(a|aa)+\\1$,plain,replace\nword,,plain,replace\n").unwrap();
    fs::write(t.path().join("first.md"), "word").unwrap();
    fs::write(t.path().join("bad.md"), format!("{}!", "a".repeat(40))).unwrap();
    let o = run(&["check", "--json", "first.md", "bad.md"], t.path(), None);
    assert_eq!(code(&o), 2, "{}", out(&o));
    assert!(out(&o).is_empty());
    assert!(err(&o).contains("probe"), "{}", err(&o));
}

#[test]
fn guide_prints_the_guidance_and_exits_0() {
    let t = TempDir::new().unwrap();
    config_with_guides(t.path(), "S");
    let o = run(&["guide"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("## Guidance\nG\n"), "{}", out(&o));
    assert!(
        out(&o).contains("Guides for one kind of document: story (Story guide)."),
        "{}",
        out(&o)
    );
    assert_eq!(err(&o), "");
}

#[test]
fn guide_with_a_pack() {
    let t = TempDir::new().unwrap();
    config_with_guides(t.path(), "S");
    let o = run(&["guide", "--pack", "story"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        out(&o).contains(&format!("{STORY_HEADING}\nS\n")),
        "{}",
        out(&o)
    );
    let o = run(&["guide", "--pack", "story,story"], t.path(), None);
    assert_eq!(out(&o).matches(STORY_HEADING).count(), 1, "{}", out(&o));
    let o = run(
        &["guide", "--pack", "story", "--pack", "story"],
        t.path(),
        None,
    );
    assert_eq!(out(&o).matches(STORY_HEADING).count(), 1, "{}", out(&o));
}

#[test]
fn guide_language_and_folder() {
    let t = TempDir::new().unwrap();
    config_with_registers(t.path());
    let cfg = t.path().join("xdg").join("silverplate");
    fs::write(
        common::at(&cfg, "packs/demo/pack.toml"),
        "name = \"demo\"\nlists = [\"terms.csv\"]\nlanguage = \"ko\"\nguide = \"guide.md\"\n",
    )
    .unwrap();
    fs::write(common::at(&cfg, "packs/demo/guide.md"), "한국어 지침").unwrap();
    let o = run(&["guide"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("한국어 지침"), "{}", out(&o));
    let o = run(&["guide", "--language", "en"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!out(&o).contains("한국어 지침"), "{}", out(&o));
    assert!(!out(&o).contains("Registers (sentence endings"), "{}", out(&o));

    let o = run(&["guide"], t.path(), None);
    assert!(out(&o).contains("Registers (sentence endings for the kind of writing): public, engineering."), "{}", out(&o));
    fs::write(t.path().join(".silverplate.toml"), "chosen_packs = [\"public\"]\n").unwrap();
    fs::write(common::at(&cfg, "packs/public/guide.md"), "P").unwrap();
    fs::write(
        common::at(&cfg, "packs/public/pack.toml"),
        "name = \"public\"\ndisplay_name = \"공개 글\"\nregister = true\nlanguage = \"ko\"\nlists = [\"terms.csv\"]\nguide = \"guide.md\"\n",
    )
    .unwrap();
    let o = run(&["guide"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        out(&o).contains("## Guide for this document: 공개 글"),
        "{}",
        out(&o)
    );
    assert!(!out(&o).contains("Registers (sentence endings"), "{}", out(&o));
}

#[test]
fn guide_unknown_reader_or_pack_exits_2() {
    let t = TempDir::new().unwrap();
    config_with_guides(t.path(), "S");
    let o = run(&["guide", "--reader", "ceo"], t.path(), None);
    assert_eq!((code(&o), out(&o)), (2, String::new()));
    assert!(
        err(&o).starts_with("silverplate: unknown reader `ceo`"),
        "{}",
        err(&o)
    );
    let o = run(&["guide", "--pack", "Story"], t.path(), None);
    assert_eq!((code(&o), out(&o)), (2, String::new()));
    assert_eq!(
        err(&o),
        "silverplate: unknown pack `Story`; packs chosen by name: story\n"
    );
}

#[test]
fn guide_works_while_a_named_pack_folder_is_missing() {
    let t = TempDir::new().unwrap();
    config_with_guides(t.path(), "S");
    fs::write(
        common::at(t.path(), "xdg/silverplate/config.toml"),
        "default_packs = [\"packs/demo\"]\nnamed_packs = [\"packs/story\", \"packs/other\"]\n",
    )
    .unwrap();
    let o = run(&["guide"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        out(&o).contains("Guides for one kind of document: story (Story guide), other."),
        "{}",
        out(&o)
    );
    let o = run(&["guide", "--pack", "story"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = run(&["guide", "--pack", "other"], t.path(), None);
    assert_eq!((code(&o), out(&o)), (2, String::new()));
    assert!(
        err(&o).contains(&common::native("packs/other: pack folder not found")),
        "{}",
        err(&o)
    );
}

#[test]
fn guide_warnings_stay_in_the_text() {
    let t = TempDir::new().unwrap();
    config_with_guides(t.path(), &"s".repeat(2_001));
    let o = run(&["guide", "--pack", "story"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("## Warnings\n"), "{}", out(&o));
    assert!(
        out(&o).contains(
            "the guide of pack `story` is 2001 characters, over its budget of 2000; shorten it"
        ),
        "{}",
        out(&o)
    );
    assert_eq!(err(&o), "");
}

fn path_in(dir: &TempDir, name: &str) -> String {
    dir.path().join(name).to_str().unwrap().to_string()
}

#[test]
fn exit_codes_and_output() {
    let dir = TempDir::new().unwrap();
    let folder = dir.path();
    fs::write(
        folder.join("terms.csv"),
        "term,regex,gloss,action\n플릿,,전장비,replace\n",
    )
    .unwrap();
    fs::write(folder.join("bad.org"), "플릿 전체\n").unwrap();
    fs::write(folder.join("good.org"), "전장비 전체\n").unwrap();
    let terms = path_in(&dir, "terms.csv");
    let bad_path = path_in(&dir, "bad.org");
    let good_path = path_in(&dir, "good.org");
    let bad = run(
        &["check", "--no-default-terms", "--terms", &terms, &bad_path],
        folder,
        None,
    );
    assert_eq!(code(&bad), 1);
    assert!(out(&bad).contains("bad.org:1: replace: 플릿 → 전장비"));
    let good = run(
        &["check", "--no-default-terms", "--terms", &terms, &good_path],
        folder,
        None,
    );
    assert_eq!((code(&good), out(&good)), (0, String::new()));
    let as_json = run(
        &[
            "check",
            "--no-default-terms",
            "--terms",
            &terms,
            "--json",
            &bad_path,
        ],
        folder,
        None,
    );
    let value: serde_json::Value = serde_json::from_str(&out(&as_json)).unwrap();
    assert_eq!(value[0]["kind"], "replace");
}

#[test]
fn a_project_terms_file_in_the_working_directory_is_added() {
    let dir = TempDir::new().unwrap();
    config_with_demo_pack(dir.path());
    fs::write(
        dir.path().join(".jargon-terms.csv"),
        "term,regex,gloss\n사내약어,,풀이\n",
    )
    .unwrap();
    fs::write(dir.path().join("doc.md"), "사내약어 를 썼다\n").unwrap();
    let result = run(&["check", "doc.md"], dir.path(), None);
    assert_eq!(code(&result), 1);
    assert!(out(&result).contains("unexplained: 사내약어"));
}

#[test]
fn a_missing_file_is_a_usage_error() {
    let dir = TempDir::new().unwrap();
    config_with_demo_pack(dir.path());
    let result = run(&["check", "/nonexistent/x.org"], dir.path(), None);
    assert_eq!(code(&result), 2);
    assert_eq!(out(&result), "");
    assert!(err(&result).starts_with("silverplate: "));
}

#[test]
fn paths_print_like_python() {
    let dir = TempDir::new().unwrap();
    config_with_demo_pack(dir.path());
    fs::write(dir.path().join("doc.org"), "플릿\n").unwrap();
    let result = run(&["check", "./doc.org"], dir.path(), None);
    assert_eq!(out(&result), "doc.org:1: replace: 플릿 → 전장비\n");
}

#[test]
fn stdin_is_named_stdin_and_read_as_markdown() {
    let dir = TempDir::new().unwrap();
    config_with_demo_pack(dir.path());
    let result = run(&["check", "-"], dir.path(), Some("# 플릿\n"));
    assert_eq!(code(&result), 1);
    assert_eq!(out(&result), "<stdin>:1: replace: 플릿 → 전장비\n");
    let org = run(
        &["check", "--format", "org", "-"],
        dir.path(),
        Some("# 플릿\n"),
    );
    assert_eq!((code(&org), out(&org)), (0, String::new()));
}

#[test]
fn format_overrides_the_suffix_for_every_input() {
    let dir = TempDir::new().unwrap();
    config_with_demo_pack(dir.path());
    fs::write(dir.path().join("a.md"), "# 플릿\n").unwrap();
    let result = run(&["check", "--format", "org", "a.md"], dir.path(), None);
    assert_eq!(code(&result), 0);
}

#[test]
fn a_missing_default_config_is_a_usage_error() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.md"), "x\n").unwrap();
    let result = run(&["check", "a.md"], dir.path(), None);
    assert_eq!(code(&result), 2);
    assert!(err(&result).contains("config.toml"));
    assert_eq!(out(&result), "");
}

#[test]
fn a_silverplate_toml_in_the_working_directory_is_read() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join(".silverplate.toml"),
        "default_packs = false\nterms = [\"t.csv\"]\n",
    )
    .unwrap();
    fs::write(dir.path().join("t.csv"), DEMO_CSV).unwrap();
    fs::write(dir.path().join("doc.org"), "플릿\n").unwrap();
    let result = run(&["check", "doc.org"], dir.path(), None);
    assert_eq!(code(&result), 1);
}

#[test]
fn line_endings_number_lines_like_python() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("t.csv"), DEMO_CSV).unwrap();
    fs::write(
        dir.path().join("a.html"),
        "<p>a</p>\r<p>플릿</p>\r\n<p>플릿</p>",
    )
    .unwrap();
    fs::write(dir.path().join("b.org"), "a\r\n플릿\r\n").unwrap();
    fs::write(dir.path().join("c.org"), "a\x0c플릿\n").unwrap();
    let result = run(
        &[
            "check",
            "--no-default-terms",
            "--terms",
            "t.csv",
            "a.html",
            "b.org",
            "c.org",
        ],
        dir.path(),
        None,
    );
    assert_eq!(
        out(&result),
        "a.html:2: replace: 플릿 → 전장비\na.html:3: replace: 플릿 → 전장비\n\
         b.org:2: replace: 플릿 → 전장비\nc.org:2: replace: 플릿 → 전장비\n"
    );
}

#[test]
fn a_bad_later_file_suppresses_all_output() {
    let dir = TempDir::new().unwrap();
    config_with_demo_pack(dir.path());
    fs::write(dir.path().join("good.org"), "플릿\n").unwrap();
    fs::write(dir.path().join("bad.org"), [0xff, 0xfe]).unwrap();
    fs::write(dir.path().join("x.json"), "{").unwrap();
    let result = run(
        &["check", "good.org", "bad.org", "x.json"],
        dir.path(),
        None,
    );
    assert_eq!(code(&result), 2);
    assert_eq!(out(&result), "");
    assert!(err(&result).contains("bad.org"));
}

#[test]
fn a_closed_pipe_ends_quietly() {
    let dir = TempDir::new().unwrap();
    config_with_demo_pack(dir.path());
    fs::write(dir.path().join("big.org"), "플릿\n".repeat(5000)).unwrap();
    let mut c = command(&["check", "big.org"], dir.path());
    c.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    drop(child.stdout.take());
    let result = child.wait_with_output().unwrap();
    assert!(!err(&result).contains("panicked"), "{}", err(&result));
    assert_eq!(code(&result), 1);
}

#[test]
fn long_options_accept_unique_prefixes() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("t.csv"), DEMO_CSV).unwrap();
    fs::write(dir.path().join("doc.org"), "플릿\n").unwrap();
    let result = run(
        &["check", "--no-def", "--js", "--terms", "t.csv", "doc.org"],
        dir.path(),
        None,
    );
    assert_eq!(code(&result), 1);
    let value: serde_json::Value = serde_json::from_str(&out(&result)).unwrap();
    assert_eq!(value[0]["file"], "doc.org");
}

/// Runs the binary under a pseudo-terminal (BSD `script`) and returns stdout.
/// `script` echoes the end-of-file it sends to its input as `^D` plus two
/// backspaces; that echo is not the binary's output, so it is dropped.
#[cfg(target_os = "macos")]
fn on_a_terminal(args: &[&str], dir: &Path) -> String {
    let output = without_packs_vars(&mut Command::new("script"))
        .args(["-q", "/dev/null", BIN])
        .args(args)
        .current_dir(dir)
        .env("XDG_CONFIG_HOME", dir.join("xdg"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("HOME", dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    String::from_utf8(output.stdout)
        .unwrap()
        .replace("\r\n", "\n")
        .replace("^D\u{8}\u{8}", "")
}

#[cfg(target_os = "macos")]
#[test]
fn rituals_only_on_a_terminal() {
    let dir = TempDir::new().unwrap();
    config_with_demo_pack(dir.path());
    fs::write(dir.path().join("doc.org"), "플릿\n").unwrap();
    fs::write(dir.path().join("clean.org"), "전장비\n").unwrap();
    let text = on_a_terminal(&["check", "doc.org"], dir.path());
    assert_eq!(text.lines().next(), Some("hello!"), "{text:?}");
    assert_eq!(text.trim_end().lines().last(), Some("bye!"), "{text:?}");
    let json = on_a_terminal(&["check", "--json", "doc.org"], dir.path());
    assert!(!json.contains("hello!"), "{json:?}");
    let piped = run(&["check", "doc.org"], dir.path(), None);
    assert!(!out(&piped).contains("hello!"));
    let clean = on_a_terminal(&["check", "clean.org"], dir.path());
    assert_eq!(clean.trim_end(), "hello!\nbye!");
}

#[test]
fn uppercase_suffixes_pick_the_same_reader_as_lowercase() {
    let dir = TempDir::new().unwrap();
    let d = dir.path();
    fs::write(
        d.join("t.csv"),
        "term,regex,gloss,action\n플릿,,전장비,replace\n",
    )
    .unwrap();
    let html = "<script>플릿</script>\n";
    let org = "#+begin_src\n플릿\n#+end_src\n";
    fs::write(d.join("page.HTML"), html).unwrap();
    fs::write(d.join("notes.ORG"), org).unwrap();
    // The same text read as Markdown is flagged, so a missed suffix shows.
    fs::write(d.join("a.md"), html).unwrap();
    fs::write(d.join("b.md"), org).unwrap();
    let o = run(
        &[
            "check",
            "--no-default-terms",
            "--terms",
            "t.csv",
            "page.HTML",
            "notes.ORG",
            "a.md",
            "b.md",
        ],
        d,
        None,
    );
    assert_eq!(
        out(&o),
        "a.md:1: replace: 플릿 → 전장비\nb.md:2: replace: 플릿 → 전장비\n"
    );
    assert_eq!(code(&o), 1);
}

/// Writes the reader `id` with one list under `xdg/silverplate/readers/<id>/`.
fn reader_in(dir: &Path, id: &str, csv: &str) {
    let folder = common::at(dir, "xdg/silverplate/readers").join(id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("pack.toml"),
        format!("name = \"{id}\"\nlists = [\"terms.csv\"]\n"),
    )
    .unwrap();
    fs::write(folder.join("terms.csv"), csv).unwrap();
}

#[test]
fn a_reader_keeps_a_word_the_default_pack_flags() {
    let dir = TempDir::new().unwrap();
    config_with_demo_pack(dir.path());
    reader_in(
        dir.path(),
        "semicon-leader",
        "term,regex,gloss,action\n플릿,,,keep\n",
    );
    let plain = run(&["check", "-"], dir.path(), Some("플릿 확인\n"));
    assert_eq!(code(&plain), 1);
    assert!(out(&plain).contains("<stdin>:1: replace: 플릿 → 전장비"));
    let read = run(
        &["check", "--reader", "semicon-leader", "-"],
        dir.path(),
        Some("플릿 확인\n"),
    );
    assert_eq!((code(&read), out(&read)), (0, String::new()));
}

#[test]
fn a_reader_adds_its_own_words() {
    let dir = TempDir::new().unwrap();
    config_with_demo_pack(dir.path());
    reader_in(
        dir.path(),
        "it-reader",
        "term,regex,gloss,action\nKPI,,핵심 지표,replace\n",
    );
    let o = run(
        &["check", "--reader", "it-reader", "-"],
        dir.path(),
        Some("KPI 점검\n"),
    );
    assert_eq!(code(&o), 1);
    assert_eq!(out(&o), "<stdin>:1: replace: KPI → 핵심 지표\n");
}

#[test]
fn an_unknown_reader_is_a_usage_error() {
    let dir = TempDir::new().unwrap();
    config_with_demo_pack(dir.path());
    let o = run(&["check", "--reader", "ceo", "-"], dir.path(), Some("x\n"));
    assert_eq!((code(&o), out(&o)), (2, String::new()));
    assert!(err(&o).contains("unknown reader `ceo`"), "{}", err(&o));
}

#[test]
fn a_reader_loads_without_the_default_packs() {
    let dir = TempDir::new().unwrap();
    config_with_demo_pack(dir.path());
    reader_in(
        dir.path(),
        "it-reader",
        "term,regex,gloss,action\nKPI,,핵심 지표,replace\n",
    );
    let o = run(
        &["check", "--no-default-terms", "--reader", "it-reader", "-"],
        dir.path(),
        Some("KPI 플릿\n"),
    );
    assert_eq!(out(&o), "<stdin>:1: replace: KPI → 핵심 지표\n");
}

/// Like `reader_in`, but the reader writes for engineers.
fn engineer_reader_in(dir: &Path, id: &str, csv: &str) {
    let folder = common::at(dir, "xdg/silverplate/readers").join(id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("pack.toml"),
        format!("name = \"{id}\"\nlists = [\"terms.csv\"]\naudience = \"engineer\"\n"),
    )
    .unwrap();
    fs::write(folder.join("terms.csv"), csv).unwrap();
}

/// Replaces the demo pack's list.
fn demo_pack_csv(dir: &Path, csv: &str) {
    fs::write(common::at(dir, "xdg/silverplate/packs/demo/terms.csv"), csv).unwrap();
}

#[test]
fn an_engineer_reader_is_quiet_on_management_rows() {
    let dir = TempDir::new().unwrap();
    config_with_demo_pack(dir.path());
    demo_pack_csv(
        dir.path(),
        "term,regex,gloss,action,audience\np95,,삭제,replace,management\n플릿,,전장비,replace,\nBH-FDR,,다중 검정 보정,explain,\n",
    );
    engineer_reader_in(
        dir.path(),
        "process-engineer",
        "term,regex,gloss,action\n커밋,,,keep\n",
    );
    let plain = run(&["check", "-"], dir.path(), Some("p95 플릿 BH-FDR\n"));
    assert_eq!(code(&plain), 1);
    let text = out(&plain);
    assert!(text.contains("p95"), "{text}");
    assert!(text.contains("플릿"), "{text}");
    assert!(text.contains("BH-FDR"), "{text}");

    let read = run(
        &["check", "--reader", "process-engineer", "-"],
        dir.path(),
        Some("p95 플릿 BH-FDR\n"),
    );
    assert_eq!(code(&read), 1);
    let text = out(&read);
    assert!(!text.contains("p95"), "{text}");
    assert!(text.contains("플릿"), "{text}");
    assert!(text.contains("BH-FDR"), "{text}");
}

#[test]
fn a_developer_reader_keeps_software_words() {
    let dir = TempDir::new().unwrap();
    config_with_demo_pack(dir.path());
    demo_pack_csv(
        dir.path(),
        "term,regex,gloss,action,audience\n커밋,,,explain,\n플릿,,전장비,replace,\n",
    );
    engineer_reader_in(
        dir.path(),
        "developer",
        "term,regex,gloss,action\n커밋,,,keep\n",
    );
    let o = run(
        &["check", "--reader", "developer", "-"],
        dir.path(),
        Some("커밋 플릿\n"),
    );
    assert_eq!(code(&o), 1);
    assert_eq!(out(&o), "<stdin>:1: replace: 플릿 → 전장비\n");
}

/// The lists read from a fake GitLab packs project, and `silverplate packs`.
mod remote {
    use super::*;
    use crate::common::fake_gitlab::{closed_port_url, FakeGitlab};
    use crate::common::{format_date, now_epoch};

    const TOKEN: &str = "tok-SECRET-0123456789";
    const WRONG_TOKEN: &str = "tok-WRONG-9876543210";
    const HEAD1: &str = "1111111111111111111111111111111111111111";
    const HEAD2: &str = "2222222222222222222222222222222222222222";
    const HEAD3: &str = "3333333333333333333333333333333333333333";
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

    /// Runs `args` from an empty folder with an empty `HOME` and config folder, so no
    /// local list exists: whatever is found came from the packs copy in `cache`. `vars`
    /// are the packs variables to set; every run checks that no token ever prints.
    fn cli_env(args: &[&str], vars: &[(&str, &str)], cache: &Path, stdin: Option<&str>) -> Output {
        let home = TempDir::new().unwrap();
        let mut c = Command::new(BIN);
        without_packs_vars(&mut c)
            .args(args)
            .current_dir(home.path())
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path().join("xdg"))
            .env("XDG_STATE_HOME", home.path().join("state"))
            .env("SILVERPLATE_CACHE_DIR", cache);
        for (k, v) in vars {
            c.env(k, v);
        }
        let o = output(c, stdin);
        for secret in [TOKEN, WRONG_TOKEN] {
            assert!(!out(&o).contains(secret), "token on stdout: {}", out(&o));
            assert!(!err(&o).contains(secret), "token on stderr: {}", err(&o));
        }
        o
    }

    /// `cli_env` in remote mode: the packs project at `url`, read with `token`.
    fn cli_remote(
        args: &[&str],
        url: &str,
        cache: &Path,
        token: &str,
        stdin: Option<&str>,
    ) -> Output {
        let vars = [
            ("SILVERPLATE_PACKS_URL", url),
            ("SILVERPLATE_PACKS_TOKEN", token),
        ];
        cli_env(args, &vars, cache, stdin)
    }

    /// `cli_env` in copy-only mode: no URL, no token, GitLab never asked.
    fn cli_offline(args: &[&str], cache: &Path, stdin: Option<&str>) -> Output {
        cli_env(args, &[("SILVERPLATE_PACKS_OFFLINE", "1")], cache, stdin)
    }

    /// The dates a copy made between `before` and `after` can carry.
    fn days(before: u64, after: u64) -> Vec<String> {
        let mut d = vec![format_date(before), format_date(after)];
        d.dedup();
        d
    }

    /// `text` is `template` with `{date}` replaced by one of `dates`.
    fn dated(text: &str, template: &str, dates: &[String]) -> bool {
        dates.iter().any(|d| text == template.replace("{date}", d))
    }

    fn gloss(o: &Output) -> String {
        let v: serde_json::Value = serde_json::from_str(&out(o)).unwrap();
        v[0]["gloss"].as_str().unwrap_or_default().to_string()
    }

    /// One `check` that builds the copy; returns the dates it can carry.
    fn first_copy(url: &str, cache: &Path) -> Vec<String> {
        let before = now_epoch();
        let o = cli_remote(&["check", "-"], url, cache, TOKEN, Some("플릿\n"));
        assert_eq!(code(&o), 1, "{}", err(&o));
        days(before, now_epoch())
    }

    #[test]
    fn record_reads_the_current_lists_from_the_packs_copy() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();
        let url = fake.url();
        let run_here = |args: &[&str], stdin: Option<&str>| {
            let mut c = Command::new(BIN);
            without_packs_vars(&mut c)
                .args(args)
                .current_dir(home.path())
                .env("HOME", home.path())
                .env("XDG_CONFIG_HOME", home.path().join("xdg"))
                .env("XDG_STATE_HOME", home.path().join("state"))
                .env("SILVERPLATE_CACHE_DIR", cache.path())
                .env("SILVERPLATE_PACKS_URL", &url)
                .env("SILVERPLATE_PACKS_TOKEN", TOKEN)
                .env_remove("SILVERPLATE_RECORD");
            output(c, stdin)
        };
        // A check in which the copy's one row, 플릿, does not fire.
        let o = run_here(&["check", "-"], Some("확인\n"));
        assert_eq!(code(&o), 0, "{}", err(&o));
        let o = run_here(&["record", "--json"], None);
        assert_eq!(code(&o), 0, "{}", err(&o));
        assert_eq!(err(&o), "");
        let json: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
        assert_eq!(json["never_fired"], 1, "{json}");
    }

    #[test]
    fn the_cli_reads_its_lists_from_gitlab() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let first = cli_remote(
            &["check", "--json", "-"],
            &fake.url(),
            cache.path(),
            TOKEN,
            Some("플릿 확인\n"),
        );
        assert_eq!(code(&first), 1, "{}", err(&first));
        assert_eq!(err(&first), "");
        assert_eq!(
            out(&first),
            "[{\"file\": \"<stdin>\", \"where\": 1, \"kind\": \"replace\", \"term\": \"플릿\", \
             \"gloss\": \"전장비\"}]\n"
        );
        fake.put_file("packs/demo/terms.csv", terms("모든 장비").as_bytes());
        fake.set_head(HEAD2);
        let second = cli_remote(
            &["check", "--json", "-"],
            &fake.url(),
            cache.path(),
            TOKEN,
            Some("플릿 확인\n"),
        );
        assert_eq!(code(&second), 1, "{}", err(&second));
        assert_eq!(gloss(&second), "모든 장비");
        assert_eq!(err(&second), "");
    }

    #[test]
    fn local_mode_is_unchanged_without_the_variables() {
        // `paths_print_like_python`, with the environment cleared...
        let dir = TempDir::new().unwrap();
        config_with_demo_pack(dir.path());
        fs::write(dir.path().join("doc.org"), "플릿\n").unwrap();
        let mut cleared = command(&["check", "./doc.org"], dir.path());
        cleared
            .env_clear()
            .env("XDG_CONFIG_HOME", dir.path().join("xdg"))
            .env("XDG_STATE_HOME", dir.path().join("state"))
            .env("HOME", dir.path());
        let result = output(cleared, None);
        assert_eq!(out(&result), "doc.org:1: replace: 플릿 → 전장비\n");
        assert_eq!(err(&result), "");
        // ...and with the URL and token empty and a cache folder alone.
        let cache = dir.path().join("cache");
        let mut empty = command(&["check", "./doc.org"], dir.path());
        empty
            .env("SILVERPLATE_PACKS_URL", "")
            .env("SILVERPLATE_PACKS_TOKEN", "")
            .env("SILVERPLATE_CACHE_DIR", &cache);
        let result = output(empty, None);
        assert_eq!(out(&result), "doc.org:1: replace: 플릿 → 전장비\n");
        assert_eq!(err(&result), "");
        assert!(!cache.exists());
    }

    #[test]
    fn unreachable_with_a_copy_warns_on_stderr_and_still_checks() {
        let fake = packs_repo();
        let url = fake.url();
        let cache = TempDir::new().unwrap();
        let dates = first_copy(&url, cache.path());
        fake.stop();
        let o = cli_remote(&["check", "-"], &url, cache.path(), TOKEN, Some("플릿\n"));
        assert_eq!(code(&o), 1, "{}", err(&o));
        assert_eq!(out(&o), "<stdin>:1: replace: 플릿 → 전장비\n");
        let warning = "silverplate: word lists from {date} (GitLab not reachable)\n";
        assert!(dated(&err(&o), warning, &dates), "{}", err(&o));
    }

    #[test]
    fn unreachable_without_a_copy_exits_2_and_says_how_to_import() {
        let cache = TempDir::new().unwrap();
        let o = cli_remote(
            &["check", "-"],
            &closed_port_url(),
            cache.path(),
            TOKEN,
            Some("플릿\n"),
        );
        assert_eq!(code(&o), 2);
        assert_eq!(out(&o), "");
        let e = err(&o);
        assert!(e.starts_with("silverplate: no word lists yet"), "{e}");
        assert!(e.contains("GitLab is not reachable"), "{e}");
        assert!(e.contains("silverplate packs import"), "{e}");
    }

    #[test]
    fn a_refused_token_exits_2_and_never_prints_the_token() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let check = |token: &str| {
            cli_remote(
                &["check", "-"],
                &fake.url(),
                cache.path(),
                token,
                Some("플릿\n"),
            )
        };
        let refused = check(WRONG_TOKEN);
        assert_eq!((code(&refused), out(&refused)), (2, String::new()));
        let e = err(&refused);
        assert!(
            e.contains("GitLab refused the packs token (status 401)"),
            "{e}"
        );
        // The fake got the token and echoed it in its 401 body.
        let sent = fake.requests().iter().any(|(_, headers)| {
            headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("private-token") && v == WRONG_TOKEN)
        });
        assert!(sent);
        // A copy does not stand in for a refused token, and `packs sync` says the same.
        first_copy(&fake.url(), cache.path());
        let again = check(WRONG_TOKEN);
        assert_eq!((code(&again), out(&again)), (2, String::new()));
        let sync = cli_remote(
            &["packs", "sync"],
            &fake.url(),
            cache.path(),
            WRONG_TOKEN,
            None,
        );
        assert_eq!((code(&sync), out(&sync)), (2, String::new()));
        let e = err(&sync);
        assert!(e.contains("GitLab refused the packs token"), "{e}");
    }

    #[test]
    fn curl_missing_is_unreachable_with_the_reason() {
        let fake = packs_repo();
        let url = fake.url();
        let cache = TempDir::new().unwrap();
        let dates = first_copy(&url, cache.path());
        let vars = [
            ("SILVERPLATE_PACKS_URL", url.as_str()),
            ("SILVERPLATE_PACKS_TOKEN", TOKEN),
            ("SILVERPLATE_CURL", "/nonexistent/curl"),
        ];
        let o = cli_env(&["check", "-"], &vars, cache.path(), Some("플릿\n"));
        assert_eq!(code(&o), 1, "{}", err(&o));
        assert_eq!(out(&o), "<stdin>:1: replace: 플릿 → 전장비\n");
        let warning =
            "silverplate: word lists from {date} (GitLab not reachable, curl not found)\n";
        assert!(dated(&err(&o), warning, &dates), "{}", err(&o));
    }

    #[test]
    fn packs_sync_reports_updated_then_up_to_date() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let sync = || cli_remote(&["packs", "sync"], &fake.url(), cache.path(), TOKEN, None);
        let before = now_epoch();
        let first = sync();
        assert_eq!(
            (code(&first), out(&first), err(&first)),
            (
                0,
                "updated to 11111111 (3 files changed)\n".into(),
                "".into()
            )
        );
        let again = sync();
        let dates = days(before, now_epoch());
        assert_eq!(code(&again), 0, "{}", err(&again));
        let line = "up to date: 11111111 (checked {date})\n";
        assert!(dated(&out(&again), line, &dates), "{}", out(&again));
        fake.put_file("packs/demo/terms.csv", terms("모든 장비").as_bytes());
        fake.set_head(HEAD2);
        let moved = sync();
        assert_eq!(
            (code(&moved), out(&moved), err(&moved)),
            (
                0,
                "updated to 22222222 (1 files changed)\n".into(),
                "".into()
            )
        );
        let check = cli_remote(
            &["check", "--json", "-"],
            &fake.url(),
            cache.path(),
            TOKEN,
            Some("플릿\n"),
        );
        assert_eq!(gloss(&check), "모든 장비");
    }

    #[test]
    fn packs_sync_offline_uses_the_copy_and_says_why() {
        let fake = packs_repo();
        let url = fake.url();
        let cache = TempDir::new().unwrap();
        let dates = first_copy(&url, cache.path());
        fake.stop();
        let o = cli_remote(&["packs", "sync"], &url, cache.path(), TOKEN, None);
        assert_eq!(code(&o), 0, "{}", err(&o));
        let line = "GitLab not reachable; using the copy from {date}\n";
        assert!(dated(&out(&o), line, &dates), "{}", out(&o));
        let warning = "silverplate: word lists from {date} (GitLab not reachable)\n";
        assert!(dated(&err(&o), warning, &dates), "{}", err(&o));
        let none = TempDir::new().unwrap();
        let o = cli_remote(&["packs", "sync"], &url, none.path(), TOKEN, None);
        assert_eq!((code(&o), out(&o)), (2, String::new()));
        assert!(err(&o).contains("silverplate packs import"), "{}", err(&o));
    }

    #[test]
    fn packs_verify_accepts_a_sound_folder_and_names_a_broken_one() {
        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("checkout");
        fs::create_dir_all(common::at(&repo, "packs/demo")).unwrap();
        fs::write(
            repo.join("config.toml"),
            "default_packs = [\"packs/demo\"]\n",
        )
        .unwrap();
        fs::write(common::at(&repo, "packs/demo/pack.toml"), PACK_TOML).unwrap();
        fs::write(common::at(&repo, "packs/demo/terms.csv"), terms("전장비")).unwrap();
        let repo_arg = repo.to_str().unwrap();
        let ok = run(&["packs", "verify", repo_arg], dir.path(), None);
        assert_eq!(
            (code(&ok), out(&ok), err(&ok)),
            (0, "ok\n".into(), "".into())
        );
        fs::write(
            common::at(&repo, "packs/demo/pack.toml"),
            "name = \"demo\"\nlists = [\"missing.csv\"]\n",
        )
        .unwrap();
        fs::create_dir_all(common::at(&repo, "readers/it-reader")).unwrap();
        fs::write(
            common::at(&repo, "readers/it-reader/pack.toml"),
            "name = \"it-reader\"\naudience = \"board\"\nlists = [\"t.csv\"]\n",
        )
        .unwrap();
        fs::write(common::at(&repo, "readers/it-reader/t.csv"), terms("전장비")).unwrap();
        let bad = run(&["packs", "verify", repo_arg], dir.path(), None);
        assert_eq!((code(&bad), out(&bad)), (1, String::new()));
        let e = err(&bad);
        assert!(e.contains("missing.csv"), "{e}");
        assert!(e.contains("audience must be management or engineer"), "{e}");
        assert!(e.lines().all(|l| l.starts_with("silverplate: ")), "{e}");
        let nowhere = run(
            &["packs", "verify", "/nonexistent/checkout"],
            dir.path(),
            None,
        );
        assert_eq!((code(&nowhere), out(&nowhere)), (2, String::new()));
    }

    #[test]
    fn no_default_terms_without_a_reader_does_not_need_gitlab_or_a_copy() {
        let lists = TempDir::new().unwrap();
        let list = lists.path().join("terms.csv");
        fs::write(&list, terms("전장비")).unwrap();
        let cache = TempDir::new().unwrap();
        let args = [
            "check",
            "--no-default-terms",
            "--terms",
            list.to_str().unwrap(),
            "-",
        ];
        let o = cli_remote(
            &args,
            &closed_port_url(),
            cache.path(),
            TOKEN,
            Some("플릿\n"),
        );
        assert_eq!(code(&o), 1, "{}", err(&o));
        assert_eq!(out(&o), "<stdin>:1: replace: 플릿 → 전장비\n");
        assert_eq!(err(&o), "");
        // A reader is read from the packs copy, so it still needs one.
        let with_reader = [&args[..4], &["--reader", "it-reader", "-"]].concat();
        let o = cli_remote(
            &with_reader,
            &closed_port_url(),
            cache.path(),
            TOKEN,
            Some("플릿\n"),
        );
        assert_eq!(code(&o), 2, "{}", err(&o));
        assert!(err(&o).contains("silverplate packs import"), "{}", err(&o));
    }

    #[test]
    fn no_default_terms_reads_a_chosen_pack_from_the_copy() {
        let fake = packs_repo();
        fake.put_file(
            "config.toml",
            b"default_packs = [\"packs/demo\"]\nnamed_packs = [\"packs/story\"]\n",
        );
        fake.put_file(
            "packs/story/pack.toml",
            b"name = \"story\"\nlists = [\"terms.csv\"]\n",
        );
        fake.put_file(
            "packs/story/terms.csv",
            "term,regex,gloss,action\n본인,,저,replace\n".as_bytes(),
        );
        let url = fake.url();
        let (a, b, dir) = (
            TempDir::new().unwrap(),
            TempDir::new().unwrap(),
            TempDir::new().unwrap(),
        );
        let export = dir.path().join("lists");
        let export_arg = export.to_str().unwrap();
        first_copy(&url, a.path());
        // `cli_env` gives the command an empty config folder, so the pack can only come from
        // the packs copy.
        let args = ["check", "--no-default-terms", "--pack", "story", "-"];
        let o = cli_remote(&args, &url, a.path(), TOKEN, Some("본인 확인\n"));
        assert_eq!(code(&o), 1, "{}", err(&o));
        assert_eq!(out(&o), "<stdin>:1: replace: 본인 → 저\n");
        let ex = cli_remote(
            &["packs", "export", export_arg],
            &url,
            a.path(),
            TOKEN,
            None,
        );
        assert_eq!(code(&ex), 0, "{}", err(&ex));
        let im = cli_offline(&["packs", "import", export_arg], b.path(), None);
        assert_eq!(code(&im), 0, "{}", err(&im));
        let o = cli_offline(&args, b.path(), Some("본인 확인\n"));
        assert_eq!(code(&o), 1, "{}", err(&o));
        assert_eq!(out(&o), "<stdin>:1: replace: 본인 → 저\n");
    }

    #[test]
    fn packs_verify_names_a_path_that_leaves_the_checkout() {
        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("checkout");
        // A pack beside the checkout and a file elsewhere: both load, so only the
        // path rule finds them.
        fs::create_dir_all(dir.path().join("outside")).unwrap();
        fs::write(common::at(dir.path(), "outside/pack.toml"), PACK_TOML).unwrap();
        fs::write(common::at(dir.path(), "outside/terms.csv"), terms("전장비")).unwrap();
        let elsewhere = dir.path().join("elsewhere.txt");
        fs::write(&elsewhere, "not a guide\n").unwrap();
        fs::create_dir_all(common::at(&repo, "packs/demo")).unwrap();
        fs::write(
            repo.join("config.toml"),
            "default_packs = [\"packs/demo\", \"../outside\"]\n",
        )
        .unwrap();
        fs::write(
            common::at(&repo, "packs/demo/pack.toml"),
            format!("{PACK_TOML}guide = '{}'\n", elsewhere.display()),
        )
        .unwrap();
        fs::write(common::at(&repo, "packs/demo/terms.csv"), terms("전장비")).unwrap();
        let o = run(
            &["packs", "verify", repo.to_str().unwrap()],
            dir.path(),
            None,
        );
        assert_eq!((code(&o), out(&o)), (1, String::new()), "{}", err(&o));
        let e = err(&o);
        assert!(e.contains("config.toml: `default_packs`"), "{e}");
        assert!(e.contains("../outside"), "{e}");
        assert!(e.contains(&common::native("packs/demo/pack.toml: `guide`")), "{e}");
        assert!(!e.contains("not a guide"), "{e}");
        assert!(e.lines().all(|l| l.starts_with("silverplate: ")), "{e}");
    }

    #[test]
    fn export_then_import_moves_a_copy_between_cache_dirs() {
        let fake = packs_repo();
        let url = fake.url();
        let (a, b, dir) = (
            TempDir::new().unwrap(),
            TempDir::new().unwrap(),
            TempDir::new().unwrap(),
        );
        let export = dir.path().join("lists");
        let export_arg = export.to_str().unwrap();
        let before = now_epoch();
        let on_a = cli_remote(
            &["check", "--json", "-"],
            &url,
            a.path(),
            TOKEN,
            Some("플릿 확인\n"),
        );
        let dates = days(before, now_epoch());
        assert_eq!(code(&on_a), 1, "{}", err(&on_a));
        let ex = cli_remote(
            &["packs", "export", export_arg],
            &url,
            a.path(),
            TOKEN,
            None,
        );
        assert_eq!(code(&ex), 0, "{}", err(&ex));
        let line = format!("exported 11111111 from {{date}} to {export_arg}\n");
        assert!(dated(&out(&ex), &line, &dates), "{}", out(&ex));
        let empty = TempDir::new().unwrap();
        let none = cli_remote(
            &["packs", "export", export_arg],
            &url,
            empty.path(),
            TOKEN,
            None,
        );
        assert_eq!((code(&none), out(&none)), (2, String::new()));
        fake.stop();
        let im = cli_remote(
            &["packs", "import", export_arg],
            &url,
            b.path(),
            TOKEN,
            None,
        );
        assert_eq!(code(&im), 0, "{}", err(&im));
        let line = "imported 11111111 from {date}\n";
        assert!(dated(&out(&im), line, &dates), "{}", out(&im));
        let on_b = cli_remote(
            &["check", "--json", "-"],
            &url,
            b.path(),
            TOKEN,
            Some("플릿 확인\n"),
        );
        assert_eq!(code(&on_b), 1, "{}", err(&on_b));
        assert_eq!(out(&on_b), out(&on_a));
        let warning = "silverplate: word lists from {date} (GitLab not reachable)\n";
        assert!(dated(&err(&on_b), warning, &dates), "{}", err(&on_b));
    }

    #[test]
    fn a_broken_export_is_not_imported_and_the_problem_is_named() {
        let fake = packs_repo();
        let url = fake.url();
        let (a, b, dir) = (
            TempDir::new().unwrap(),
            TempDir::new().unwrap(),
            TempDir::new().unwrap(),
        );
        let export = dir.path().join("lists");
        let export_arg = export.to_str().unwrap();
        first_copy(&url, a.path());
        let ex = cli_remote(
            &["packs", "export", export_arg],
            &url,
            a.path(),
            TOKEN,
            None,
        );
        assert_eq!(code(&ex), 0, "{}", err(&ex));
        fs::remove_file(common::at(&export, "packs/demo/terms.csv")).unwrap();
        let im = cli_offline(&["packs", "import", export_arg], b.path(), None);
        assert_eq!((code(&im), out(&im)), (2, String::new()));
        let e = err(&im);
        assert!(e.contains("was not imported"), "{e}");
        assert!(e.contains(&common::native("packs/demo/terms.csv")), "{e}");
        assert!(!e.contains("staging-"), "{e}");
        let st = cli_offline(&["packs", "status"], b.path(), None);
        assert!(out(&st).ends_with("no copy\n"), "{}", out(&st));
    }

    #[test]
    fn an_older_import_does_not_replace_a_newer_copy() {
        let fake = packs_repo();
        let url = fake.url();
        let (a, b, dir) = (
            TempDir::new().unwrap(),
            TempDir::new().unwrap(),
            TempDir::new().unwrap(),
        );
        let export = dir.path().join("lists");
        let export_arg = export.to_str().unwrap();
        first_copy(&url, a.path());
        let ex = cli_remote(
            &["packs", "export", export_arg],
            &url,
            a.path(),
            TOKEN,
            None,
        );
        assert_eq!(code(&ex), 0, "{}", err(&ex));
        // A stale folder: its lists were last confirmed long ago.
        let meta = export.join("silverplate-copy.json");
        let mut info: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&meta).unwrap()).unwrap();
        info["fetched_at"] = 1_000_000_000.into();
        info["checked_at"] = 1_000_000_000.into();
        fs::write(&meta, info.to_string()).unwrap();
        fake.put_file("packs/demo/terms.csv", terms("모든 장비").as_bytes());
        fake.set_head(HEAD2);
        let dates = first_copy(&url, b.path());
        fake.stop();
        let im = cli_remote(
            &["packs", "import", export_arg],
            &url,
            b.path(),
            TOKEN,
            None,
        );
        assert_eq!(code(&im), 0, "{}", err(&im));
        let line = "kept the newer copy from {date}\n";
        assert!(dated(&out(&im), line, &dates), "{}", out(&im));
        let on_b = cli_remote(
            &["check", "--json", "-"],
            &url,
            b.path(),
            TOKEN,
            Some("플릿\n"),
        );
        assert_eq!(gloss(&on_b), "모든 장비");
        let st = cli_remote(&["packs", "status"], &url, b.path(), TOKEN, None);
        assert!(
            out(&st).contains(&format!("commit: {HEAD2}\n")),
            "{}",
            out(&st)
        );
    }

    #[test]
    fn a_commit_that_does_not_load_is_held_back() {
        let fake = packs_repo();
        let cache = TempDir::new().unwrap();
        let dates = first_copy(&fake.url(), cache.path());
        fake.put_file(
            "packs/demo/pack.toml",
            b"name = \"demo\"\nlists = [\"gone.csv\"]\n",
        );
        fake.set_head(HEAD3);
        let sync = cli_remote(&["packs", "sync"], &fake.url(), cache.path(), TOKEN, None);
        assert_eq!(code(&sync), 0, "{}", err(&sync));
        let line = "kept the copy from {date}\n";
        assert!(dated(&out(&sync), line, &dates), "{}", out(&sync));
        let e = err(&sync);
        let lead = "silverplate: the newest word lists (commit 33333333) do not load: ";
        assert!(e.starts_with(lead), "{e}");
        assert!(e.contains("gone.csv"), "{e}");
        let check = cli_remote(
            &["check", "-"],
            &fake.url(),
            cache.path(),
            TOKEN,
            Some("플릿\n"),
        );
        assert_eq!(code(&check), 1, "{}", err(&check));
        assert_eq!(out(&check), "<stdin>:1: replace: 플릿 → 전장비\n");
        let e = err(&check);
        assert!(e.contains("(commit 33333333) do not load"), "{e}");
        let st = cli_remote(&["packs", "status"], &fake.url(), cache.path(), TOKEN, None);
        assert!(
            out(&st).contains(&format!("commit: {HEAD1}\n")),
            "{}",
            out(&st)
        );
    }

    #[test]
    fn guide_reads_the_copy_in_copy_only_mode() {
        let fake = packs_repo();
        fake.put_file(
            "packs/demo/pack.toml",
            b"name = \"demo\"\nlists = [\"terms.csv\"]\nguide = \"guide.md\"\n",
        );
        fake.put_file("packs/demo/guide.md", b"FROM-THE-COPY");
        let url = fake.url();
        let (a, b, dir) = (
            TempDir::new().unwrap(),
            TempDir::new().unwrap(),
            TempDir::new().unwrap(),
        );
        let export = dir.path().join("lists");
        let export_arg = export.to_str().unwrap();
        first_copy(&url, a.path());
        let ex = cli_remote(
            &["packs", "export", export_arg],
            &url,
            a.path(),
            TOKEN,
            None,
        );
        assert_eq!(code(&ex), 0, "{}", err(&ex));
        let im = cli_offline(&["packs", "import", export_arg], b.path(), None);
        assert_eq!(code(&im), 0, "{}", err(&im));
        // `cli_env` gives the command an empty config folder, so the guide can only come
        // from the imported copy.
        let g = cli_offline(&["guide"], b.path(), None);
        assert_eq!(code(&g), 0, "{}", err(&g));
        assert!(
            out(&g).contains("## Guidance\nFROM-THE-COPY"),
            "{}",
            out(&g)
        );
    }

    #[test]
    fn copy_only_mode_reads_an_imported_copy_and_never_asks_gitlab() {
        let fake = packs_repo();
        let url = fake.url();
        let (a, b, dir) = (
            TempDir::new().unwrap(),
            TempDir::new().unwrap(),
            TempDir::new().unwrap(),
        );
        let export = dir.path().join("lists");
        let export_arg = export.to_str().unwrap();
        let dates = first_copy(&url, a.path());
        let ex = cli_remote(
            &["packs", "export", export_arg],
            &url,
            a.path(),
            TOKEN,
            None,
        );
        assert_eq!(code(&ex), 0, "{}", err(&ex));
        let asked = fake.requests().len();
        let none = cli_offline(&["check", "-"], b.path(), Some("플릿\n"));
        assert_eq!((code(&none), out(&none)), (2, String::new()));
        assert!(
            err(&none).contains("silverplate packs import"),
            "{}",
            err(&none)
        );
        let sync = cli_offline(&["packs", "sync"], b.path(), None);
        let refused = "silverplate: packs sync is not available on this PC (copy-only mode; use \
                       silverplate packs import)\n";
        assert_eq!(
            (code(&sync), out(&sync), err(&sync)),
            (2, String::new(), refused.to_string())
        );
        let im = cli_offline(&["packs", "import", export_arg], b.path(), None);
        assert_eq!(code(&im), 0, "{}", err(&im));
        let check = cli_offline(&["check", "-"], b.path(), Some("플릿\n"));
        assert_eq!(code(&check), 1, "{}", err(&check));
        assert_eq!(out(&check), "<stdin>:1: replace: 플릿 → 전장비\n");
        let warning = "silverplate: word lists from {date} (copy imported by hand; GitLab is not \
                       used on this PC)\n";
        assert!(dated(&err(&check), warning, &dates), "{}", err(&check));
        let st = cli_offline(&["packs", "status"], b.path(), None);
        assert_eq!(code(&st), 0, "{}", err(&st));
        assert!(out(&st).contains("copy-only"), "{}", out(&st));
        assert!(
            out(&st).contains(&format!("commit: {HEAD1}\n")),
            "{}",
            out(&st)
        );
        assert_eq!(fake.requests().len(), asked);
    }

    #[test]
    fn packs_status_names_the_repo_and_the_copy_and_never_the_token() {
        let fake = packs_repo();
        let url = fake.url();
        let cache = TempDir::new().unwrap();
        let status = |url: &str| cli_remote(&["packs", "status"], url, cache.path(), TOKEN, None);
        let empty = status(&url);
        assert_eq!(
            (code(&empty), out(&empty), err(&empty)),
            (0, format!("packs repo: {url}\nno copy\n"), "".into())
        );
        let dates = first_copy(&url, cache.path());
        let asked = fake.requests().len();
        let full = status(&url);
        assert_eq!(code(&full), 0, "{}", err(&full));
        let template =
            format!("packs repo: {url}\nstored source: {url}\ncommit: {HEAD1}\nfetched: {{date}}\nchecked: {{date}}\n");
        assert!(dated(&out(&full), &template, &dates), "{}", out(&full));
        assert_eq!(fake.requests().len(), asked, "status never asks GitLab");
        // A URL that carries a user and password is refused, and never echoed.
        let with_login = url.replacen("http://", "http://user:pw-SECRET@", 1);
        let shown = status(&with_login);
        assert_eq!(code(&shown), 2, "{}", err(&shown));
        assert_eq!(out(&shown), "");
        assert!(
            err(&shown).contains("SILVERPLATE_PACKS_URL"),
            "{}",
            err(&shown)
        );
        assert!(!err(&shown).contains("pw-SECRET"), "{}", err(&shown));
        // Without a packs repo, the subcommands that need one say so.
        let dir = TempDir::new().unwrap();
        let not_configured = "silverplate: no packs repo configured (SILVERPLATE_PACKS_URL)\n";
        for sub in [["packs", "status"], ["packs", "sync"]] {
            let o = run(&sub, dir.path(), None);
            assert_eq!(
                (code(&o), out(&o), err(&o)),
                (2, String::new(), not_configured.to_string())
            );
        }
    }
}

#[test]
fn check_pack_applies_a_named_packs_rows() {
    let t = TempDir::new().unwrap();
    config_with_registers(t.path());
    let o = run(&["check", "-"], t.path(), Some("범위를 적으십시오.\n"));
    assert_eq!(code(&o), 0, "{}", out(&o));
    let o = run(&["check", "--pack", "public", "-"], t.path(), Some("범위를 적으십시오.\n"));
    assert_eq!(code(&o), 1);
    assert!(out(&o).contains("명령 (~십시오)"), "{}", out(&o));
    let o = run(&["check", "--pack", "nope", "-"], t.path(), Some("x\n"));
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("unknown pack `nope`"));
}

#[test]
fn a_mixed_language_run_prints_each_warning_once() {
    let t = TempDir::new().unwrap();
    config_with_registers(t.path());
    let config = common::at(t.path(), "xdg/silverplate/config.toml");
    // An unknown key: every load of the lists warns about it.
    fs::write(
        &config,
        "default_packs = [\"packs/demo\", \"packs/en\"]\nnamed_packs = [\"packs/public\", \"packs/engineering\"]\nextra = 1\n",
    )
    .unwrap();
    fs::write(t.path().join("ko.md"), "결과를 확인했다.\n").unwrap();
    fs::write(t.path().join("en.md"), "We checked it.\n").unwrap();
    fs::write(t.path().join("en2.md"), "We checked it again.\n").unwrap();
    let o = run(
        &["check", "--pack", "public", "ko.md", "en.md", "ko.md", "en2.md"],
        t.path(),
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        err(&o),
        format!(
            "silverplate: {}: unknown key `extra` ignored\nsilverplate: en.md: pack `public` is for \
             Korean documents and this document is English; its rows and guidance were not used\n",
            config.display()
        )
    );
}

#[test]
fn a_broken_project_file_is_reported_without_the_input_name() {
    let t = TempDir::new().unwrap();
    config_with_demo_pack(t.path());
    fs::write(t.path().join(".silverplate.toml"), "language = \"kr\"\n").unwrap();
    fs::write(t.path().join("ko.md"), "플릿\n").unwrap();
    // Detecting the language reads the file first; with `--language` the load reads it.
    for args in [&["check", "ko.md"][..], &["check", "--language", "ko", "ko.md"]] {
        let o = run(args, t.path(), None);
        assert_eq!((code(&o), out(&o)), (2, String::new()), "{args:?}");
        let e = err(&o);
        let path = e
            .strip_prefix("silverplate: ")
            .and_then(|rest| rest.strip_suffix(": language must be ko or en\n"));
        assert!(
            path.is_some_and(|p| Path::new(p).is_absolute()
                && p.ends_with(&common::native("/.silverplate.toml"))),
            "{args:?}: {e}"
        );
    }
}

#[test]
fn guide_applies_the_whole_folder_file() {
    let t = TempDir::new().unwrap();
    config_with_demo_pack(t.path());
    fs::write(t.path().join("extra.csv"), "term,regex,gloss,action\n별도목록,,따로,replace\n").unwrap();
    fs::write(t.path().join(".jargon-terms.csv"), "term,regex,gloss,action\n폴더목록,,여기,replace\n").unwrap();
    fs::write(
        t.path().join(".silverplate.toml"),
        "default_packs = false\nterms = [\"extra.csv\"]\n",
    )
    .unwrap();
    let o = run(&["guide"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    for word in ["- 별도목록 → 따로\n", "- 폴더목록 → 여기\n"] {
        assert!(out(&o).contains(word), "{}", out(&o));
    }
    assert!(!out(&o).contains("플릿"), "{}", out(&o));
    fs::write(t.path().join(".silverplate.toml"), "terms = [\n").unwrap();
    let o = run(&["guide"], t.path(), None);
    assert_eq!((code(&o), out(&o)), (2, String::new()));
    assert!(err(&o).contains(".silverplate.toml"), "{}", err(&o));
}

#[test]
fn each_file_gets_its_own_language() {
    let t = TempDir::new().unwrap();
    config_with_registers(t.path());
    fs::write(t.path().join("ko.md"), "Validation 결과를 확인했다.\n").unwrap();
    fs::write(t.path().join("en.md"), "We utilize the Validation set.\n").unwrap();
    let o = run(&["check", "--json", "ko.md", "en.md"], t.path(), None);
    let found: Vec<(String, String)> = serde_json::from_str::<serde_json::Value>(&out(&o)).unwrap()
        .as_array().unwrap().iter()
        .map(|f| (f["file"].as_str().unwrap().into(), f["term"].as_str().unwrap().into())).collect();
    assert_eq!(found, [("ko.md".into(), "Validation".into()), ("en.md".into(), "utilize".into())]);
    let o = run(&["check", "--json", "--language", "en", "ko.md"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", out(&o));
}

#[test]
fn sp_reg_1_findings_are_caught() {
    let t = TempDir::new().unwrap();
    config_with_registers(t.path());
    fs::write(t.path().join(".silverplate.toml"), "chosen_packs = [\"public\"]\n").unwrap();
    let page = "범위를 적으십시오.\n본인의 정리 문서에서 확인합니다.\n여러분의 검토가 필요합니다.\n\
> \"먼저 적으십시오.\"\n\n범위는 [3~6]이고 상한은 [4~15]입니다.\n\n이것이 **\"정답\"**을 줍니다.\n\n\
## 출처\n- [1] A. Author, \"Validation of models,\" 2024.\n";
    fs::write(t.path().join("page.md"), page).unwrap();
    let o = run(&["check", "--json", "page.md"], t.path(), None);
    let found: Vec<(u64, String)> = serde_json::from_str::<serde_json::Value>(&out(&o)).unwrap()
        .as_array().unwrap().iter()
        .map(|f| (f["where"].as_u64().unwrap(), f["term"].as_str().unwrap().into())).collect();
    assert_eq!(found, [(1, "명령 (~십시오)".into()), (2, "본인".into()), (3, "여러분".into()),
                       (6, "~".into()), (8, "**".into())]);
    fs::remove_file(t.path().join(".silverplate.toml")).unwrap();
    let o = run(&["check", "--pack", "engineering", "-"], t.path(), Some("이 도구는 파일을 읽습니다.\n"));
    assert_eq!(code(&o), 1);
    let o = run(&["check", "--pack", "engineering", "-"], t.path(), Some("이 도구는 파일을 읽는다.\n"));
    assert_eq!(code(&o), 0, "{}", out(&o));
}

#[test]
fn guide_words_show_personal_rows() {
    let t = TempDir::new().unwrap();
    config_with_demo_pack(t.path());
    let cfg = t.path().join("xdg").join("silverplate");
    fs::write(
        common::at(&cfg, "packs/demo/terms.csv"),
        "term,regex,gloss,action\n재다 (계산·측정),재(?:다|어|고|는),측정하다,replace\n",
    )
    .unwrap();
    fs::create_dir_all(cfg.join("personal")).unwrap();
    fs::write(
        common::at(&cfg, "personal/terms.csv"),
        "term,regex,gloss,action,source\n재다 (계산·측정),,계측하다,replace,Ann 2026-12-02\n",
    )
    .unwrap();
    let o = run(&["guide"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("- 재다 (계산·측정) → 계측하다\n"), "{}", out(&o));
    assert!(!out(&o).contains("측정하다"), "{}", out(&o));
}

/// The lines of the record in `dir`'s state folder, each parsed; none without a record.
fn record_lines(dir: &Path) -> Vec<serde_json::Value> {
    fs::read_to_string(common::at(dir, "state/silverplate/record.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// `command`, recording whatever the shell running the tests has set.
fn recording(args: &[&str], dir: &Path) -> Command {
    let mut c = command(args, dir);
    c.env_remove("SILVERPLATE_RECORD");
    c
}

#[test]
fn check_records_under_xdg_state_home() {
    let t = TempDir::new().unwrap();
    config_with_demo_pack(t.path());
    fs::write(t.path().join("a.md"), "비밀 계획의 플릿\n").unwrap();
    let o = output(recording(&["check", "a.md"], t.path()), None);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert_eq!(err(&o), "");
    let lines = record_lines(t.path());
    assert_eq!(lines.len(), 1);
    assert_eq!((&lines[0]["type"], &lines[0]["via"]), (&"check".into(), &"cli".into()));
    assert_eq!(lines[0]["findings"][0]["term"], "플릿");
    assert_eq!(lines[0]["findings"][0]["pack"], "demo");
    assert!(lines[0]["doc"].is_string(), "{}", lines[0]);
    let record = fs::read_to_string(common::at(t.path(), "state/silverplate/record.jsonl")).unwrap();
    assert!(!record.contains("비밀"), "{record}");
    assert!(!t.path().join(".local").exists(), "the record went under HOME");
    // The same file again is unchanged: nothing is written.
    output(recording(&["check", "a.md"], t.path()), None);
    assert_eq!(record_lines(t.path()).len(), 1);
    // Standard input without a name is no document: every run is written.
    for _ in 0..2 {
        let o = output(recording(&["check", "-"], t.path()), Some("플릿\n"));
        assert_eq!(code(&o), 1, "{}", err(&o));
    }
    let lines = record_lines(t.path());
    assert_eq!(lines.len(), 3);
    assert!(lines[2]["doc"].is_null(), "{}", lines[2]);
}

#[test]
fn measurement_runs_are_not_recorded() {
    let t = TempDir::new().unwrap();
    config_with_demo_pack(t.path());
    fs::write(t.path().join("t.csv"), DEMO_CSV).unwrap();
    fs::write(t.path().join("a.md"), "플릿\n").unwrap();
    for args in [
        &["check", "--no-default-terms", "--terms", "t.csv", "a.md"][..],
        &["check", "--terms", "t.csv", "a.md"],
        &["check", "--no-record", "a.md"],
    ] {
        let o = output(recording(args, t.path()), None);
        assert_eq!(code(&o), 1, "{args:?}: {}", err(&o));
    }
    for args in [&["check", "a.md"][..], &["check", "--terms", "t.csv", "--record", "a.md"]] {
        let mut off = recording(args, t.path());
        off.env("SILVERPLATE_RECORD", "0");
        let o = output(off, None);
        assert_eq!(code(&o), 1, "{args:?}: {}", err(&o));
    }
    assert_eq!(record_lines(t.path()).len(), 0);
    let o = output(recording(&["check", "--terms", "t.csv", "--record", "a.md"], t.path()), None);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert_eq!(record_lines(t.path()).len(), 1);
}

#[test]
fn document_names_a_single_input() {
    let t = TempDir::new().unwrap();
    config_with_demo_pack(t.path());
    for d in ["tmp1", "tmp2"] {
        fs::create_dir_all(t.path().join(d)).unwrap();
        fs::write(t.path().join(d).join("copy.md"), "플릿\n").unwrap();
    }
    for copy in ["tmp1/copy.md", "tmp2/copy.md"] {
        let o = output(recording(&["check", "--document", "drafts/x/ko.md", copy], t.path()), None);
        assert_eq!(code(&o), 1, "{}", err(&o));
        assert_eq!(out(&o), format!("{copy}:1: replace: 플릿 → 전장비\n"));
    }
    assert_eq!(record_lines(t.path()).len(), 1);
    // Standard input can carry the name too; the text is the same, so nothing is written.
    let named = ["check", "--document", "drafts/x/ko.md", "-"];
    let o = output(recording(&named, t.path()), Some("플릿\n"));
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert_eq!(record_lines(t.path()).len(), 1);
    // Without the name, the two copies are two documents.
    for copy in ["tmp1/copy.md", "tmp2/copy.md"] {
        output(recording(&["check", copy], t.path()), None);
    }
    let lines = record_lines(t.path());
    assert_eq!(lines.len(), 3);
    assert_ne!(lines[0]["doc"], lines[1]["doc"]);
    assert_ne!(lines[1]["doc"], lines[2]["doc"]);
    let two = ["check", "--document", "drafts/x/ko.md", "tmp1/copy.md", "tmp2/copy.md"];
    let o = output(recording(&two, t.path()), None);
    assert_eq!(code(&o), 2);
    assert_eq!(out(&o), "");
    assert_eq!(err(&o), "silverplate: --document needs exactly one input\n");
    assert_eq!(record_lines(t.path()).len(), 3);
}

#[test]
fn concurrent_checks_keep_every_line() {
    let t = TempDir::new().unwrap();
    config_with_demo_pack(t.path());
    let names: Vec<String> = (0..8).map(|n| format!("f{n}.md")).collect();
    for (n, name) in names.iter().enumerate() {
        fs::write(t.path().join(name), format!("플릿 {n}\n")).unwrap();
    }
    // Twice: the second round finds every file unchanged in the index the first one wrote.
    for _ in 0..2 {
        let children: Vec<_> = names
            .iter()
            .map(|name| {
                let mut c = recording(&["check", name], t.path());
                c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
                c.spawn().unwrap()
            })
            .collect();
        for child in children {
            let o = child.wait_with_output().unwrap();
            assert_eq!(code(&o), 1, "{}", err(&o));
        }
    }
    let lines = record_lines(t.path());
    assert_eq!(lines.len(), 8);
    let docs: std::collections::HashSet<&str> =
        lines.iter().map(|l| l["doc"].as_str().unwrap()).collect();
    assert_eq!(docs.len(), 8);
}

#[test]
fn an_unwritable_record_only_warns() {
    let t = TempDir::new().unwrap();
    config_with_demo_pack(t.path());
    fs::create_dir_all(t.path().join("state")).unwrap();
    fs::write(common::at(t.path(), "state/silverplate"), "a file, not a folder").unwrap();
    fs::write(t.path().join("a.md"), "플릿\n").unwrap();
    fs::write(t.path().join("b.md"), "커밋\n").unwrap();
    let unrecorded = output(recording(&["check", "--no-record", "a.md", "b.md"], t.path()), None);
    let o = output(recording(&["check", "a.md", "b.md"], t.path()), None);
    assert_eq!(code(&o), 1);
    assert_eq!(out(&o), out(&unrecorded));
    assert!(out(&o).starts_with("a.md:1: replace: 플릿 → 전장비\n"), "{}", out(&o));
    // Two inputs, one warning.
    let stderr = err(&o);
    let warnings: Vec<&str> = stderr.lines().collect();
    assert_eq!(warnings.len(), 1, "{stderr}");
    assert!(warnings[0].starts_with("silverplate: record: "), "{stderr}");
    assert!(warnings[0].ends_with("; the check result is unchanged"), "{stderr}");
}

#[test]
fn a_deleted_record_starts_again() {
    let t = TempDir::new().unwrap();
    config_with_demo_pack(t.path());
    fs::write(t.path().join("a.md"), "플릿\n").unwrap();
    let o = output(recording(&["check", "a.md"], t.path()), None);
    assert_eq!(code(&o), 1, "{}", err(&o));
    fs::remove_file(common::at(t.path(), "state/silverplate/record.jsonl")).unwrap();
    // The index is still there; the unchanged file is written again all the same.
    let o = output(recording(&["check", "a.md"], t.path()), None);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert_eq!(record_lines(t.path()).len(), 1);
    let o = run(&["record"], t.path(), None);
    assert!(out(&o).starts_with("checks 1 "), "{}", out(&o));
}

#[test]
fn a_state_folder_that_is_not_absolute_only_warns() {
    let t = TempDir::new().unwrap();
    config_with_demo_pack(t.path());
    fs::write(t.path().join("a.md"), "플릿\n").unwrap();
    let mut relative = recording(&["check", "a.md"], t.path());
    relative.env("XDG_STATE_HOME", "state");
    let mut unset = recording(&["check", "a.md"], t.path());
    unset.env_remove("XDG_STATE_HOME").env_remove("HOME").env_remove("USERPROFILE");
    for c in [relative, unset] {
        let o = output(c, None);
        assert_eq!(code(&o), 1, "{}", err(&o));
        assert_eq!(out(&o), "a.md:1: replace: 플릿 → 전장비\n");
        let stderr = err(&o);
        assert!(stderr.starts_with("silverplate: record: "), "{stderr}");
        assert!(stderr.contains("not an absolute path"), "{stderr}");
        assert!(stderr.ends_with("; the check result is unchanged\n"), "{stderr}");
        assert_eq!(stderr.lines().count(), 1, "{stderr}");
    }
    assert!(!t.path().join("state").exists(), "recorded under a relative XDG_STATE_HOME");
    assert!(!t.path().join(".local").exists(), "recorded under the working folder");
}

const JAE: &str = "재다 (계산·측정)";

/// The demo pack with the row `재다 (계산·측정)` and a file `a.md` with two findings of it.
fn jae_setup(dir: &Path) {
    config_with_demo_pack(dir);
    fs::write(
        common::at(dir, "xdg/silverplate/packs/demo/terms.csv"),
        format!("term,regex,gloss,action\n{JAE},재(?:다|어|고|는),측정하다,replace\n"),
    )
    .unwrap();
    fs::write(dir.join("a.md"), "길이를 재고 기록한다.\n\n폭을 재고 적는다.\n").unwrap();
}

fn personal_file(dir: &Path) -> std::path::PathBuf {
    common::at(dir, "xdg/silverplate/personal/terms.csv")
}

#[test]
fn personal_add_then_check_reflects_it_at_once() {
    let t = TempDir::new().unwrap();
    jae_setup(t.path());
    let o = run(&["check", "a.md"], t.path(), None);
    assert!(out(&o).contains("측정하다"), "{}", out(&o));
    let o = run(
        &["personal", "add", JAE, "--use", "계측하다", "--all", "--by", "Ann"],
        t.path(),
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        out(&o),
        format!(
            "added to {}: {JAE} → 계측하다 (all writing)\n",
            personal_file(t.path()).display()
        )
    );
    let o = run(&["check", "a.md"], t.path(), None);
    assert!(out(&o).contains("계측하다") && !out(&o).contains("측정하다"), "{}", out(&o));
}

#[test]
fn personal_add_needs_a_scope() {
    let t = TempDir::new().unwrap();
    jae_setup(t.path());
    let o = run(&["personal", "add", JAE, "--keep"], t.path(), None);
    assert_eq!(code(&o), 2);
    assert!(!personal_file(t.path()).exists());
}

#[test]
fn personal_preview_writes_nothing() {
    let t = TempDir::new().unwrap();
    jae_setup(t.path());
    let o = output(
        recording(&["personal", "add", JAE, "--keep", "--all", "--preview", "a.md"], t.path()),
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        out(&o),
        format!("preview: 2 findings of \"{JAE}\" in a.md would be removed\n")
    );
    assert!(!common::at(t.path(), "xdg/silverplate/personal").exists());
    assert!(!t.path().join("state").exists(), "the preview wrote a record");
    let o = run(
        &["personal", "add", "새말", "--keep", "--all", "--preview", "a.md"],
        t.path(),
        None,
    );
    assert_eq!(out(&o), "preview: \"새말\" has no row yet; the new row would add 0 findings in a.md\n");
}

#[test]
fn personal_add_records_the_sentence_only_in_the_record() {
    let t = TempDir::new().unwrap();
    jae_setup(t.path());
    let o = output(recording(&["check", "a.md"], t.path()), None);
    assert_eq!(code(&o), 1, "{}", err(&o));
    let key = record_lines(t.path())[0]["doc"].clone();
    let o = output(
        recording(
            &[
                "personal", "add", JAE, "--use", "계측하다", "--all", "--sentence", "길이를 재고",
                "--document", "a.md",
            ],
            t.path(),
        ),
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let csv = fs::read_to_string(personal_file(t.path())).unwrap();
    assert!(!csv.contains("길이를"), "{csv}");
    let lines = record_lines(t.path());
    let add = lines.iter().find(|l| l["type"] == "personal_add").expect("a personal_add line");
    assert_eq!(add["sentence"], "길이를 재고");
    assert_eq!(add["scope"], "all");
    assert_eq!(add["kind"], "replace");
    assert_eq!(add["use"], "계측하다");
    assert_eq!(add["doc"], key);

    let mut off = recording(&["personal", "add", "FEA", "--keep", "--all"], t.path());
    off.env("SILVERPLATE_RECORD", "0");
    assert_eq!(code(&output(off, None)), 0);
    assert_eq!(record_lines(t.path()).len(), lines.len());
}

#[test]
fn personal_add_keys_a_name_as_the_check_recorded_it() {
    // `check --document a.md` keyed a.md as a name, so the row's line must too, although a.md
    // is also a file in this folder.
    let t = TempDir::new().unwrap();
    jae_setup(t.path());
    let o = output(recording(&["check", "--document", "a.md", "a.md"], t.path()), None);
    assert_eq!(code(&o), 1, "{}", err(&o));
    let key = record_lines(t.path())[0]["doc"].clone();
    let add = recording(
        &["personal", "add", "FEA", "--keep", "--all", "--document", "a.md"],
        t.path(),
    );
    assert_eq!(code(&output(add, None)), 0);
    let lines = record_lines(t.path());
    let add = lines.iter().find(|l| l["type"] == "personal_add").expect("a personal_add line");
    assert_eq!(add["doc"], key);
}

#[test]
fn personal_list_and_remove() {
    let t = TempDir::new().unwrap();
    jae_setup(t.path());
    let dir = common::at(t.path(), "xdg/silverplate/personal");
    let o = run(&["personal", "list"], t.path(), None);
    assert_eq!(out(&o), format!("no personal rows yet ({})\n", dir.display()));
    reader_in(t.path(), "process-engineer", DEMO_CSV);
    for args in [
        &["personal", "add", JAE, "--use", "계측하다", "--all", "--by", "Ann"][..],
        &["personal", "add", "FEA", "--keep", "--reader", "process-engineer", "--by", "Ann"],
    ] {
        assert_eq!(code(&output(recording(args, t.path()), None)), 0);
    }
    let o = run(&["personal", "list"], t.path(), None);
    let date = fs::read_to_string(personal_file(t.path()))
        .unwrap()
        .lines()
        .last()
        .unwrap()
        .rsplit(' ')
        .next()
        .unwrap()
        .to_string();
    assert!(date.len() == 10 && date.starts_with("20"), "{date}");
    assert_eq!(
        out(&o),
        format!(
            "all writing: {JAE} → 계측하다 (Ann {date})\nreader process-engineer: keep FEA (Ann {date})\n"
        )
    );
    let o = output(recording(&["personal", "remove", JAE, "--all"], t.path()), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), format!("removed from {}: {JAE}\n", personal_file(t.path()).display()));
    assert!(record_lines(t.path()).iter().any(|l| l["type"] == "personal_remove"));
    let o = run(&["personal", "list", "--reader", "process-engineer"], t.path(), None);
    assert_eq!(out(&o), format!("reader process-engineer: keep FEA (Ann {date})\n"));
    let o = run(&["personal", "list", "--reader", "nobody"], t.path(), None);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("nobody"), "{}", err(&o));
    let o = run(&["personal", "remove", JAE, "--all"], t.path(), None);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("terms.csv"), "{}", err(&o));
}

#[test]
fn personal_terms_are_trimmed_and_a_hash_is_no_comment() {
    let t = TempDir::new().unwrap();
    jae_setup(t.path());
    let file = personal_file(t.path());
    let o = output(recording(&["personal", "add", "  FEA ", "--keep", "--all"], t.path()), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), format!("added to {}: keep FEA (all writing)\n", file.display()));
    let o = output(recording(&["personal", "remove", " FEA", "--all"], t.path()), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), format!("removed from {}: FEA\n", file.display()));
    let lines = record_lines(t.path());
    let terms: Vec<&str> = lines.iter().map(|l| l["term"].as_str().unwrap()).collect();
    assert_eq!(terms, ["FEA", "FEA"]);
    let o = run(&["personal", "add", "#태그", "--keep", "--all", "--by", "Ann"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = run(&["personal", "list"], t.path(), None);
    assert!(out(&o).starts_with("all writing: keep #태그 (Ann "), "{}", out(&o));
    let o = run(&["guide"], t.path(), None);
    assert!(out(&o).contains("- #태그: keep as written\n"), "{}", out(&o));
    let o = run(&["personal", "remove", "#태그", "--all"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    for args in [
        &["personal", "add", " ", "--keep", "--all"][..],
        &["personal", "remove", " ", "--all"],
    ] {
        let o = run(args, t.path(), None);
        assert_eq!(code(&o), 2, "{args:?}");
        assert_eq!(err(&o), "silverplate: the term is empty\n", "{args:?}");
    }
}

/// Every file under `dir`, as paths relative to it, sorted.
fn files_under(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(folder) = todo.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                todo.push(path);
            } else {
                let rel = path.strip_prefix(dir).unwrap();
                found.push(rel.to_string_lossy().into_owned());
            }
        }
    }
    found.sort();
    found
}

#[test]
fn the_personal_folder_holds_only_the_rows() {
    let t = TempDir::new().unwrap();
    jae_setup(t.path());
    reader_in(t.path(), "process-engineer", DEMO_CSV);
    for args in [
        &["personal", "add", "FEA", "--keep", "--all"][..],
        &["personal", "add", "FEA", "--keep", "--reader", "process-engineer"],
        &["personal", "add", "BH", "--explain", "--all"],
        &["personal", "remove", "FEA", "--all"],
    ] {
        let o = run(args, t.path(), None);
        assert_eq!(code(&o), 0, "{args:?}: {}", err(&o));
    }
    let dir = common::at(t.path(), "xdg/silverplate/personal");
    assert_eq!(files_under(&dir), [common::native("readers/process-engineer.csv"), "terms.csv".into()]);
    assert!(common::at(t.path(), "state/silverplate/personal.lock").is_file());
    // An add that fails leaves nothing behind either.
    let t = TempDir::new().unwrap();
    jae_setup(t.path());
    fs::create_dir_all(common::at(t.path(), "xdg/silverplate/personal")).unwrap();
    fs::write(personal_file(t.path()), "term,regex,gloss,action,source\nA,,,sometimes,x\n").unwrap();
    let o = run(&["personal", "add", "FEA", "--keep", "--all"], t.path(), None);
    assert_eq!(code(&o), 2, "{}", err(&o));
    let dir = common::at(t.path(), "xdg/silverplate/personal");
    assert_eq!(files_under(&dir), ["terms.csv"]);
}

#[test]
fn an_unknown_reader_is_refused() {
    let t = TempDir::new().unwrap();
    jae_setup(t.path());
    let o = run(&["personal", "add", "FEA", "--keep", "--reader", "nobody"], t.path(), None);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("nobody"), "{}", err(&o));
    assert!(!common::at(t.path(), "xdg/silverplate/personal").exists());
}

#[test]
fn record_with_no_record_yet() {
    let t = TempDir::new().unwrap();
    config_with_demo_pack(t.path());
    let o = run(&["record"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        out(&o),
        format!(
            "no record yet: checks are recorded in {}\n",
            common::at(t.path(), "state/silverplate/record.jsonl").display()
        )
    );
}

#[test]
fn record_text_layout() {
    let t = TempDir::new().unwrap();
    jae_setup(t.path());
    let o = output(recording(&["check", "a.md"], t.path()), None);
    assert_eq!(code(&o), 1, "{}", err(&o));
    let add = recording(
        &["personal", "add", JAE, "--use", "계측하다", "--all", "--document", "a.md"],
        t.path(),
    );
    assert_eq!(code(&output(add, None)), 0);
    let o = output(recording(&["check", "a.md"], t.path()), None);
    assert_eq!(code(&o), 1, "{}", err(&o));
    let o = run(&["record", "--since", "2020-01-01"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let text = out(&o);
    assert!(
        text.starts_with(
            "checks 2 (command line 2, AI apps 0, editor 0) · personal rows added 1 · since 2020-01-01\n"
        ),
        "{text}"
    );
    let header = text.lines().find(|l| l.starts_with("pack / rule")).expect("a header");
    assert_eq!(
        header.split_whitespace().collect::<Vec<_>>(),
        ["pack", "/", "rule", "fired", "accepted", "overridden", "left"]
    );
    let pos = |needle: &str| text.find(needle).unwrap_or_else(|| panic!("no {needle}: {text}"));
    assert!(pos("\ndemo\n") < pos("\npersonal\n"), "{text}");
    assert!(text.contains(&format!("most overridden: {JAE} (2)\n")), "{text}");
    assert!(
        text.contains(&format!("your rows: {JAE} → 계측하다 (all writing, ")),
        "{text}"
    );
    let o = run(&["record", "--since", "2020-01-01", "--json"], t.path(), None);
    let json: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(json["checks"], 2);
    assert_eq!(json["command_line"], 2);
    assert_eq!(json["personal_rows_added"], 1);
    let demo = json["packs"].as_array().unwrap().iter().find(|p| p["pack"] == "demo").unwrap();
    let rule = &demo["rules"][0];
    assert_eq!((&rule["term"], &rule["fired"], &rule["overridden"]), (&JAE.into(), &2.into(), &2.into()));
    // No --since: the whole record.
    let o = run(&["record"], t.path(), None);
    assert!(out(&o).lines().next().unwrap().ends_with("· whole record"), "{}", out(&o));
}

#[test]
fn bad_lines_are_skipped_and_counted() {
    let t = TempDir::new().unwrap();
    jae_setup(t.path());
    let o = output(recording(&["check", "a.md"], t.path()), None);
    assert_eq!(code(&o), 1, "{}", err(&o));
    let path = common::at(t.path(), "state/silverplate/record.jsonl");
    let mut text = fs::read_to_string(&path).unwrap();
    text.push_str("{\"v\":1,\"type\":\"che\nnot json\n");
    fs::write(&path, text).unwrap();
    let o = run(&["record"], t.path(), None);
    assert_eq!(code(&o), 0);
    assert_eq!(err(&o), "2 record lines could not be read and were skipped\n");
    assert!(out(&o).starts_with("checks 1 "), "{}", out(&o));
}

#[test]
fn record_help_states_the_known_limits() {
    let t = TempDir::new().unwrap();
    let o = run(&["record", "--help"], t.path(), None);
    let help = out(&o).replace('\n', " ");
    assert!(help.contains("paragraph was deleted counts as accepted"), "{help}");
    assert!(
        help.contains("a file checked for two readers or with different chosen packs counts in both"),
        "{help}"
    );
    assert!(
        help.contains(
            "checking the same file from folders with different project settings can show \
findings as \"lists changed\""
        ),
        "{help}"
    );
    // The command line, the editor and check_file share one document for a file.
    assert!(!help.contains("entry points"), "{help}");
}

/// `check` on a one-finding file in a fresh temp folder with the model named by `option` and by
/// the environment (neither when `None`); the record's last line.
fn model_run(option: Option<&str>, env: Option<&str>) -> serde_json::Value {
    let t = TempDir::new().unwrap();
    config_with_demo_pack(t.path());
    fs::write(t.path().join("a.md"), "플릿 계획\n").unwrap();
    let mut args = vec!["check"];
    if let Some(name) = option {
        args.extend(["--model", name]);
    }
    args.push("a.md");
    let mut c = recording(&args, t.path());
    c.env_remove("SILVERPLATE_MODEL");
    if let Some(name) = env {
        c.env("SILVERPLATE_MODEL", name);
    }
    let o = output(c, None);
    assert_eq!(code(&o), 1, "{}", err(&o));
    record_lines(t.path()).pop().unwrap()
}

#[test]
fn check_records_the_model_option() {
    let line = model_run(Some("Gemini-3-Pro"), None);
    assert_eq!(line["model"], "gemini-3-pro", "{line}");
    assert!(line["chars"].is_u64(), "{line}");
}

#[test]
fn check_records_the_model_from_the_environment() {
    let line = model_run(None, Some("m-env"));
    assert_eq!(line["model"], "m-env", "{line}");
}

#[test]
fn the_option_wins_over_the_environment() {
    let line = model_run(Some("m-opt"), Some("m-env"));
    assert_eq!(line["model"], "m-opt", "{line}");
}

#[test]
fn no_model_anywhere_records_none() {
    let line = model_run(None, None);
    assert!(line.get("model").is_none(), "{line}");
}

/// The days of the report tests: a period of today's day, as the report's own default.
fn today() -> String {
    jiff::Zoned::now().date().to_string()
}

/// A config with the public pack `openlist` (default) and the own pack `ownlist` (no
/// `public` key), and a personal row; every word is one report copy never uses.
const OPEN_WORD: &str = "쿼츠스탬프";
const OWN_WORD: &str = "블루오닉스";
const PERSONAL_WORD: &str = "자수정구슬";

fn report_config(dir: &Path) {
    let cfg = dir.join("xdg").join("silverplate");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(
        cfg.join("config.toml"),
        "default_packs = [\"packs/openlist\", \"packs/ownlist\"]\n",
    )
    .unwrap();
    write_pack(&cfg, "packs/openlist", "public = true\n", &[[OPEN_WORD, "", "공개말", "replace"]]);
    write_pack(&cfg, "packs/ownlist", "", &[[OWN_WORD, "", "내말", "replace"]]);
    fs::create_dir_all(cfg.join("personal")).unwrap();
    fs::write(
        common::at(&cfg, "personal/terms.csv"),
        format!("term,regex,gloss,action\n{PERSONAL_WORD},,개인말,replace\n"),
    )
    .unwrap();
}

/// Checks `names` files holding all three words, each as a model's draft.
fn report_record(dir: &Path, names: &[&str]) {
    for name in names {
        fs::write(dir.join(name), format!("{OPEN_WORD} {OWN_WORD} {PERSONAL_WORD}\n")).unwrap();
        let o = output(recording(&["check", "--model", "Test-Model-1", name], dir), None);
        assert_eq!(code(&o), 1, "{}", err(&o));
    }
}

#[test]
fn report_writes_markdown_and_json() {
    let t = TempDir::new().unwrap();
    report_config(t.path());
    report_record(t.path(), &["one.md", "two.md", "three.md"]);
    let day = today();
    let out_dir = t.path().join("reports");
    fs::create_dir_all(&out_dir).unwrap();
    let o = run(&["report", "--since", &day, "--out", out_dir.to_str().unwrap()], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let md = out_dir.join(format!("silverplate-report-{day}-{day}.md"));
    let json = out_dir.join(format!("silverplate-report-{day}-{day}.json"));
    assert_eq!(out(&o).trim(), md.display().to_string());
    let text = fs::read_to_string(&md).unwrap();
    assert!(text.contains(&format!("silverplate report · {day} – {day}")), "{text}");
    assert!(text.contains("Model names are given by the AI and not checked."), "{text}");
    assert!(
        text.contains("Drafts differ between models; compare with the counts in mind."),
        "{text}"
    );
    assert!(text.contains("test-model-1"), "{text}");
    let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(&json).unwrap()).unwrap();
    assert_eq!(v["since"], day.as_str());
    assert_eq!(v["groups"][0]["models"][0]["drafts"], 3);
}

#[test]
fn report_on_an_empty_record() {
    let t = TempDir::new().unwrap();
    report_config(t.path());
    let day = today();
    // No record file at all.
    let o = run(&["report", "--since", &day], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let json = t.path().join(format!("silverplate-report-{day}-{day}.json"));
    let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(&json).unwrap()).unwrap();
    assert_eq!(v["groups"].as_array().unwrap().len(), 0);
    assert!(t.path().join(format!("silverplate-report-{day}-{day}.md")).exists());
    // A record with no check in the period.
    report_record(t.path(), &["one.md"]);
    let o = run(&["report", "--since", "2020-01-01", "--until", "2020-01-31"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let json = t.path().join("silverplate-report-2020-01-01-2020-01-31.json");
    let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(&json).unwrap()).unwrap();
    assert_eq!(v["groups"].as_array().unwrap().len(), 0);
    assert!(v["packs"].as_array().unwrap().is_empty());
    let md = fs::read_to_string(t.path().join("silverplate-report-2020-01-01-2020-01-31.md")).unwrap();
    assert!(md.contains("silverplate report · 2020-01-01 – 2020-01-31"), "{md}");
}

#[test]
fn report_leaks_nothing_private() {
    let t = TempDir::new().unwrap();
    report_config(t.path());
    report_record(t.path(), &["secretnotes.md", "second.md", "third.md"]);
    let lines = record_lines(t.path());
    assert_eq!(lines.len(), 3);
    // The own pack and the personal row did fire; the report still never names them.
    for line in &lines {
        let found = |pack: &str, term: &str| {
            line["findings"].as_array().unwrap().iter().any(|f| f["pack"] == pack && f["term"] == term)
        };
        assert!(found("ownlist", OWN_WORD), "{line}");
        assert!(found("personal", PERSONAL_WORD), "{line}");
    }
    let day = today();
    let o = run(&["report", "--since", &day], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let mut forbidden: Vec<String> = vec![
        PERSONAL_WORD.into(),
        OWN_WORD.into(),
        "ownlist".into(),
        "secretnotes".into(),
        t.path().display().to_string(),
        t.path().file_name().unwrap().to_string_lossy().into_owned(),
    ];
    for line in &lines {
        for key in ["content", "lists", "main", "doc"] {
            if let Some(s) = line[key].as_str() {
                forbidden.push(s.to_string());
            }
        }
    }
    for ext in ["md", "json"] {
        let text =
            fs::read_to_string(t.path().join(format!("silverplate-report-{day}-{day}.{ext}"))).unwrap();
        for word in &forbidden {
            assert!(!text.contains(word.as_str()), "{ext} holds {word}: {text}");
        }
        // The public pack is named; the personal row is only a number.
        assert!(text.contains("openlist"), "{text}");
        assert!(text.contains("personal"), "{text}");
    }
}

#[test]
fn report_since_after_until_is_an_error() {
    let t = TempDir::new().unwrap();
    report_config(t.path());
    let o = run(&["report", "--since", "2026-12-05", "--until", "2026-12-01"], t.path(), None);
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(err(&o).contains("silverplate: report: --since is after --until"), "{}", err(&o));
    assert!(!t.path().join("silverplate-report-2026-12-05-2026-12-01.md").exists());
    assert!(!t.path().join("silverplate-report-2026-12-05-2026-12-01.json").exists());
}

#[test]
fn report_until_defaults_to_today() {
    let t = TempDir::new().unwrap();
    report_config(t.path());
    let day = today();
    let o = run(&["report", "--since", "2026-01-01"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        t.path().join(format!("silverplate-report-2026-01-01-{day}.md")).exists(),
        "{}",
        out(&o)
    );
    assert!(t.path().join(format!("silverplate-report-2026-01-01-{day}.json")).exists());
}

/// A lists folder outside the config folder: `config.toml` and the `demo` pack.
fn lists_folder(dir: &Path) -> std::path::PathBuf {
    let lists = common::at(dir, "ext/lists");
    fs::create_dir_all(common::at(&lists, "packs/demo")).unwrap();
    fs::write(lists.join("config.toml"), "default_packs = [\"packs/demo\"]\n").unwrap();
    fs::write(
        common::at(&lists, "packs/demo/pack.toml"),
        "name = \"demo\"\nlists = [\"terms.csv\"]\n",
    )
    .unwrap();
    fs::write(common::at(&lists, "packs/demo/terms.csv"), DEMO_CSV).unwrap();
    lists
}

#[test]
fn check_with_a_lists_folder_uses_its_rows() {
    let dir = TempDir::new().unwrap();
    let lists = lists_folder(dir.path());
    let lists = lists.to_str().unwrap();
    // The config folder has no lists of its own.
    let o = run(&["check", "--no-record", "--lists-dir", lists, "-"], dir.path(), Some("플릿 점검을 마쳤다.\n"));
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(out(&o).contains("플릿 → 전장비"), "{}", out(&o));
}

#[test]
fn check_with_an_incomplete_lists_folder_is_a_usage_error() {
    let dir = TempDir::new().unwrap();
    let lists = dir.path().join("empty-lists");
    fs::create_dir_all(&lists).unwrap();
    let o = run(
        &["check", "--no-record", "--lists-dir", lists.to_str().unwrap(), "-"],
        dir.path(),
        Some("플릿 점검을 마쳤다.\n"),
    );
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("empty-lists"), "{}", err(&o));
    assert!(out(&o).is_empty());
}

#[test]
fn personal_add_regex_and_pack_round_trip() {
    let t = TempDir::new().unwrap();
    jae_setup(t.path());
    let draft = t.path().join("draft.md");
    fs::write(&draft, "We provide tools and provided logs.\n").unwrap();
    let rx = r"provid(?:e[ds]?|ing)\b";

    // --pack-name without --pack is refused.
    let o = run(
        &["personal", "add", "provide", "--use", "give", "--all", "--pack-name", "My voice"],
        t.path(),
        None,
    );
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("pack"), "{}", err(&o));

    // Invalid regex is refused before preview or write.
    let o = run(
        &["personal", "add", "provide", "--regex", "(bad", "--use", "give", "--pack", "my-voice", "--pack-name", "My voice"],
        t.path(),
        None,
    );
    assert_eq!(code(&o), 2);
    assert!(!common::at(t.path(), "xdg/silverplate/personal/packs/my-voice").exists());

    // Preview writes nothing.
    let o = run(
        &[
            "personal", "add", "provide", "--regex", rx, "--use", "give",
            "--pack", "my-voice", "--pack-name", "My voice",
            "--preview", draft.to_str().unwrap(),
        ],
        t.path(),
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("1 findings"), "{}", out(&o));
    assert!(!common::at(t.path(), "xdg/silverplate/personal/packs/my-voice").exists());

    // Add creates the pack and check --pack matches both inflections.
    let o = run(
        &[
            "personal", "add", "provide", "--regex", rx, "--use", "give",
            "--pack", "my-voice", "--pack-name", "My voice", "--by", "voice",
        ],
        t.path(),
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("pack my-voice"), "{}", out(&o));

    let o = run(
        &["check", "--no-record", "--pack", "my-voice", draft.to_str().unwrap()],
        t.path(),
        None,
    );
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(out(&o).contains("provide → give"), "{}", out(&o));

    // List filters to the pack, and refuses unknown packs.
    let o = run(&["personal", "list", "--pack", "my-voice"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("pack my-voice: provide → give"), "{}", out(&o));
    let o = run(&["personal", "list", "--pack", "no-such-pack"], t.path(), None);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("no-such-pack"), "{}", err(&o));

    // Collision with an existing word-list pack id (`demo` from jae_setup).
    let o = run(
        &["personal", "add", "provide", "--use", "give", "--pack", "demo", "--pack-name", "Demo"],
        t.path(),
        None,
    );
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(err(&o).contains("demo"), "{}", err(&o));

    // Removing from an unknown pack is an error naming the pack.
    let o = run(&["personal", "remove", "provide", "--pack", "no-such-pack"], t.path(), None);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("no-such-pack"), "{}", err(&o));

    // Remove the last row deletes the pack and prints the pack-removed note.
    let o = run(&["personal", "remove", "provide", "--pack", "my-voice"], t.path(), None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("removed pack my-voice"), "{}", out(&o));
    assert!(!common::at(t.path(), "xdg/silverplate/personal/packs/my-voice").exists());
}

#[test]
fn voice_scan_reports_proposals_draft_hits_and_writes_nothing() {
    let t = TempDir::new().unwrap();
    let lists = lists_folder(t.path());
    fs::create_dir_all(lists.join("voice")).unwrap();
    fs::write(
        lists.join("voice/en.csv"),
        "cluster,term,regex,note\n\
         en/give,give,\\bgiv(?:e|es|en|ing)\\b,plain\n\
         en/give,provide,\\bprovid(?:e[ds]?|ing)\\b,formal\n",
    )
    .unwrap();
    fs::write(
        lists.join("voice/ko.csv"),
        "cluster,term,regex,note\n\
         ko/use,쓰다,(?:쓰[고면서지]|쓴|쓸|씁니다|써[서요]?|썼(?:습니다|다)?),plain\n\
         ko/use,활용하다,활용(?:하[고면서는기지]|한|할|함|해[서요]?|했(?:습니다|다)?|합니),formal\n",
    )
    .unwrap();

    let corpus = t.path().join("corpus");
    fs::create_dir_all(&corpus).unwrap();
    for i in 1..=5 {
        fs::write(corpus.join(format!("en-{i}.md")), format!("We give concrete examples in note {i}.\n")).unwrap();
        fs::write(corpus.join(format!("ko-{i}.md")), format!("이 글 {i}에서는 간단한 도구를 써서 확인했다.\n")).unwrap();
    }
    let draft = t.path().join("draft.md");
    fs::write(&draft, "We provide detailed guidance here.\n").unwrap();

    let o = run(
        &[
            "voice", "scan", corpus.to_str().unwrap(),
            "--lists-dir", lists.to_str().unwrap(),
            "--draft", draft.to_str().unwrap(),
        ],
        t.path(),
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let text = out(&o);
    assert!(text.contains("5 ko"), "{text}");
    assert!(text.contains("5 en"), "{text}");
    assert!(text.contains("provide → give"), "{text}");
    assert!(text.contains("활용하다 → 쓰다"), "{text}");
    assert!(text.contains("line 1"), "{text}");

    let o = run(
        &[
            "voice", "scan", corpus.to_str().unwrap(),
            "--lists-dir", lists.to_str().unwrap(),
            "--draft", draft.to_str().unwrap(),
            "--json",
        ],
        t.path(),
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v["summary"]["ko_docs"], 5);
    assert_eq!(v["summary"]["en_docs"], 5);
    assert!(v["proposals"].as_array().unwrap().len() == 2, "{v}");
    let en = v["proposals"].as_array().unwrap().iter().find(|p| p["term"] == "provide").unwrap();
    assert_eq!(en["draft_hits"][0]["line"], 1);
    assert_eq!(en["draft_hits"][0]["matched"], "provide");
    assert_eq!(en["status"], "proposed");
    assert!(!v.to_string().contains(&corpus.display().to_string()), "{v}");

    // Read-only: neither config nor state was created/modified.
    assert!(!common::at(t.path(), "xdg/silverplate/personal").exists());
    assert!(!common::at(t.path(), "state/silverplate/record.jsonl").exists());

    // Standalone --clusters works without config.toml.
    let solo = t.path().join("en.csv");
    fs::write(
        &solo,
        "cluster,term,regex,note\n\
         en/give,give,\\bgive\\b,plain\n\
         en/give,provide,\\bprovide\\b,formal\n",
    )
    .unwrap();
    let o = run(
        &["voice", "scan", corpus.to_str().unwrap(), "--clusters", solo.to_str().unwrap(), "--language", "en", "--json"],
        t.path(),
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v["summary"]["en_docs"], 5);
    assert_eq!(v["proposals"][0]["preferred"], "give");
}
