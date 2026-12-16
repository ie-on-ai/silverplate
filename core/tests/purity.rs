use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

const FORBIDDEN: &[&str] = &[
    "std::fs",
    "std::env",
    "std::process",
    "std::net",
    "Instant",
    "SystemTime",
    "println!",
    "eprintln!",
    "std::io::stdin",
    "std::io::stdout",
];

const ALLOWED_DEPS: &[&str] = &["fancy-regex", "regex", "serde_json", "caseless"];

fn rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn core_never_touches_the_outside_world() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));

    let mut files = Vec::new();
    rs_files(&root.join("src"), &mut files);
    for file in &files {
        let text = fs::read_to_string(file).unwrap();
        for word in FORBIDDEN {
            assert!(
                !text.contains(word),
                "{} contains forbidden `{}`",
                file.display(),
                word
            );
        }
    }
}

/// Asks Cargo, so every way of declaring a dependency counts: `[dependencies.x]`,
/// target tables, build dependencies and renamed packages. Dev dependencies stay out.
#[test]
fn core_depends_only_on_allowed_crates() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let out = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .arg("--manifest-path")
        .arg(&manifest)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let metadata: Value = serde_json::from_slice(&out.stdout).unwrap();
    let core = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "silverplate-core")
        .expect("silverplate-core in cargo metadata");
    let deps = core["dependencies"].as_array().unwrap();
    assert!(!deps.is_empty(), "cargo metadata lists no dependencies");
    for dep in deps {
        if dep["kind"].as_str() == Some("dev") {
            continue;
        }
        // The real package name, also for a renamed dependency (`rename` holds the alias).
        let name = dep["name"].as_str().unwrap();
        assert!(
            ALLOWED_DEPS.contains(&name),
            "core depends on `{name}` (kind {}, target {}), which is not allowed",
            dep["kind"],
            dep["target"]
        );
    }
}
