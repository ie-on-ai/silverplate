//! Sets `SILVERPLATE_BUILD_ID`: a hash of what decides what a check finds (the compiler, the
//! features, and this crate's and the core crate's Rust sources, manifests and locked
//! dependencies). The record folds it into its fingerprints, so an install that matches
//! differently is not taken for the same lists.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

const INPUTS: [&str; 6] = [
    "src",
    "core/src",
    "Cargo.toml",
    "core/Cargo.toml",
    "Cargo.lock",
    "build.rs",
];

fn main() {
    let mut hasher = Sha256::new();
    let rustc = env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let version = Command::new(rustc)
        .arg("-vV")
        .output()
        .map(|o| o.stdout)
        .unwrap_or_default();
    feed(&mut hasher, b"rustc", &version);
    let mut features: Vec<String> = env::vars()
        .map(|(k, _)| k)
        .filter(|k| k.starts_with("CARGO_FEATURE_"))
        .collect();
    features.sort();
    feed(&mut hasher, b"features", features.join(",").as_bytes());
    let mut files = Vec::new();
    for input in INPUTS {
        println!("cargo:rerun-if-changed={input}");
        collect(Path::new(input), &mut files);
    }
    files.sort();
    for file in &files {
        let bytes = fs::read(file).unwrap_or_default();
        feed(&mut hasher, file.to_string_lossy().as_bytes(), &bytes);
    }
    let mut id = format!("{:x}", hasher.finalize());
    id.truncate(16);
    println!("cargo:rustc-env=SILVERPLATE_BUILD_ID={id}");
}

/// Adds `name` and `bytes`, each after its length, so no two inputs run together.
fn feed(hasher: &mut Sha256, name: &[u8], bytes: &[u8]) {
    for part in [name, bytes] {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
}

/// `path` if it is a source file (`.rs`, `.toml`, `Cargo.lock`), else every source file under
/// it, so editor backups and system files do not change the id. A missing path adds nothing.
fn collect(path: &Path, files: &mut Vec<PathBuf>) {
    if path.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                collect(&entry.path(), files);
            }
        }
        return;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let source = name == "Cargo.lock"
        || (!name.starts_with(['.', '#'])
            && path.extension().is_some_and(|e| e == "rs" || e == "toml"));
    if source && path.is_file() {
        files.push(path.to_path_buf());
    }
}
