//! Writes `$OUT_DIR/packs.rs`: the default packs of a config folder as a table of
//! `(id, language, lists)`, in the order of `default_packs`, each list embedded with
//! `include_str!`. The folder is `SILVERPLATE_WEB_CONFIG`, as written by
//! `scripts/hosted-config.py` (a relative path is read from `web/`); a WebAssembly build needs it,
//! and a native build (the tests) falls back to `examples/config`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const CONFIG_ENV: &str = "SILVERPLATE_WEB_CONFIG";

fn main() {
    println!("cargo:rerun-if-env-changed={CONFIG_ENV}");
    let config = match env::var_os(CONFIG_ENV) {
        Some(dir) => PathBuf::from(dir),
        None if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32") => {
            panic!("set {CONFIG_ENV} to a folder from scripts/hosted-config.py")
        }
        None => {
            let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/config");
            println!("cargo:warning={CONFIG_ENV} is not set; the packs of examples/config are embedded");
            examples
        }
    };
    let config = fs::canonicalize(&config)
        .unwrap_or_else(|e| panic!("{}: cannot read the config folder: {e}", config.display()));

    let path = config.join("config.toml");
    let table = read_toml(&path);
    let mut rows = String::new();
    for entry in strings(&table, "default_packs", &path) {
        let dir = config.join(&entry);
        let id = dir
            .file_name()
            .unwrap_or_else(|| panic!("{}: `{entry}` names no pack folder", path.display()))
            .to_string_lossy()
            .into_owned();
        let pack_path = dir.join("pack.toml");
        let pack = read_toml(&pack_path);
        let language = match pack.get("language") {
            None => "None",
            Some(toml::Value::String(code)) if code == "ko" => "Some(silverplate_core::Language::Korean)",
            Some(toml::Value::String(code)) if code == "en" => "Some(silverplate_core::Language::English)",
            Some(_) => panic!("{}: language must be ko or en", pack_path.display()),
        };
        let mut lists = String::new();
        for list in strings(&pack, "lists", &pack_path) {
            let csv = dir.join(&list);
            if !csv.is_file() {
                panic!("{}: list `{list}` not found", pack_path.display());
            }
            println!("cargo:rerun-if-changed={}", csv.display());
            let csv = csv.to_str().unwrap_or_else(|| panic!("{}: not a UTF-8 path", csv.display()));
            lists.push_str(&format!("include_str!({csv:?}), "));
        }
        rows.push_str(&format!("    ({id:?}, {language}, &[{lists}]),\n"));
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let code = format!(
        "/// The default packs of {}: (id, the document language it is for, its lists).\n\
         const PACKS: &[(&str, Option<silverplate_core::Language>, &[&str])] = &[\n{rows}];\n",
        path.display()
    );
    fs::write(out.join("packs.rs"), code).expect("write packs.rs");
}

/// Reads a TOML file, and tells cargo to run this script again when it changes.
fn read_toml(path: &Path) -> toml::Table {
    println!("cargo:rerun-if-changed={}", path.display());
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    text.parse().unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The list of strings at `key`, which must be there, as the command line requires.
fn strings(table: &toml::Table, key: &str, path: &Path) -> Vec<String> {
    table
        .get(key)
        .and_then(toml::Value::as_array)
        .and_then(|items| items.iter().map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_else(|| panic!("{}: {key} must be a list of strings", path.display()))
}
