use std::{fs, path::Path, process::{Command, Output}};
use serde_json::{json, Value};
use tempfile::TempDir;
mod common;
use common::fake_gitlab::FakeGitlab;
const BIN: &str = env!("CARGO_BIN_EXE_silverplate");

fn repo() -> FakeGitlab {
    let f = FakeGitlab::start("demo/lists");
    f.set_head(&"a".repeat(40));
    f.put_file("config.toml", b"default_packs = [\"packs/demo\"]\n");
    f.put_file("packs/demo/pack.toml", b"name=\"demo\"\nlists=[\"terms.csv\"]\n");
    f.put_file("packs/demo/terms.csv", b"term,gloss,action\nword,plain,replace\n");
    f
}
fn run(cache: &Path, url: Option<&str>, args: &[&str]) -> Output {
    let mut c = Command::new(BIN);
    for k in ["SILVERPLATE_PACKS_URL", "SILVERPLATE_PACKS_TOKEN", "SILVERPLATE_PACKS_OFFLINE", "SILVERPLATE_CURL"] { c.env_remove(k); }
    c.args(args).current_dir(cache).env("SILVERPLATE_CACHE_DIR",cache).env("XDG_STATE_HOME",cache.join("state")).env("NO_PROXY","*");
    if let Some(url) = url { c.env("SILVERPLATE_PACKS_URL",url).env("SILVERPLATE_PACKS_TOKEN","test-token"); }
    else { c.env("SILVERPLATE_PACKS_OFFLINE","1"); }
    c.output().unwrap()
}
fn ok(o: Output) { assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr)); }
fn pointer(cache: &Path) -> Value { serde_json::from_slice(&fs::read(cache.join("CURRENT")).unwrap()).unwrap() }
fn legacy(export: &Path) {
    fs::create_dir_all(export.join("packs/demo")).unwrap();
    fs::write(export.join("config.toml"), "default_packs=[\"packs/demo\"]\n").unwrap();
    fs::write(export.join("packs/demo/pack.toml"), "name=\"demo\"\nlists=[\"terms.csv\"]\n").unwrap();
    fs::write(export.join("packs/demo/terms.csv"), "term,gloss,action\nold,old,replace\n").unwrap();
    fs::write(export.join("silverplate-copy.json"), json!({"commit":"a".repeat(40),"fetched_at":1,"checked_at":1}).to_string()).unwrap();
}
#[test]
fn wrong_source_cannot_be_an_outage_fallback_or_export() {
    let a=repo(); let b=repo(); let cache=TempDir::new().unwrap();
    ok(run(cache.path(),Some(&a.url()), &["packs","sync"]));
    let url=b.url(); b.stop();
    for args in [vec!["guide"],vec!["packs","export","out"]] {
        let o=run(cache.path(),Some(&url),&args);
        assert_eq!(o.status.code(),Some(2),"{}",String::from_utf8_lossy(&o.stdout));
        assert!(o.stdout.is_empty());
        assert!(String::from_utf8_lossy(&o.stderr).contains("source"));
    }
}
#[test]
fn known_source_roundtrip_and_cross_source_import_rejection() {
    let a=repo(); let b=repo(); let cache=TempDir::new().unwrap(); let dest=TempDir::new().unwrap();
    ok(run(cache.path(),Some(&a.url()), &["packs","sync"]));
    ok(run(cache.path(),Some(&a.url()), &["packs","export","out"]));
    let exported=cache.path().join("out");
    let meta:Value=serde_json::from_slice(&fs::read(exported.join("silverplate-copy.json")).unwrap()).unwrap();
    assert_eq!(meta["schema_version"],2);
    assert!(!meta["source"].is_null());
    assert!(!meta.to_string().contains("test-token"));
    ok(run(dest.path(),None,&["packs","import",exported.to_str().unwrap()]));
    assert_eq!(pointer(dest.path())["source"],meta["source"]);
    let o=run(dest.path(),Some(&b.url()), &["packs","import",exported.to_str().unwrap()]);
    assert_eq!(o.status.code(),Some(2));
}
#[test]
fn legacy_offline_warns_and_remote_downloads_even_the_same_commit() {
    let f=repo(); let cache=TempDir::new().unwrap(); let export=TempDir::new().unwrap();
    legacy(export.path());
    ok(run(cache.path(),None,&["packs","import",export.path().to_str().unwrap()]));
    let o=run(cache.path(),None,&["guide"]);
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).contains("source unknown"));
    ok(run(cache.path(),Some(&f.url()), &["packs","sync"]));
    assert!(f.requests().iter().any(|(p,_)| p.contains("/raw")));
    assert!(!pointer(cache.path())["source"].is_null());
    let o=run(cache.path(),None,&["packs","import",export.path().to_str().unwrap()]);
    assert_eq!(o.status.code(),Some(2),"legacy must not replace a known source");
}
#[test]
fn existing_snapshot_with_valid_but_different_contents_is_not_reused() {
    let f=repo(); let cache=TempDir::new().unwrap();
    ok(run(cache.path(),Some(&f.url()), &["packs","sync"]));
    let old=pointer(cache.path());
    let mut dirs=fs::read_dir(cache.path().join("snapshots-v2")).unwrap();
    let snapshot=dirs.next().unwrap().unwrap().path().join("a".repeat(40));
    fs::write(snapshot.join("packs/demo/terms.csv"), "term,gloss,action\nword,altered,replace\n").unwrap();
    fs::remove_file(cache.path().join("CURRENT")).unwrap();
    let o=run(cache.path(),Some(&f.url()), &["packs","sync"]);
    assert_eq!(o.status.code(),Some(2),"{}",String::from_utf8_lossy(&o.stdout));
    assert!(!cache.path().join("CURRENT").exists());
    assert_eq!(old["commit"],"a".repeat(40));
}

#[test]
fn online_sync_does_not_overwrite_a_future_current_schema() {
    let f=repo(); let cache=TempDir::new().unwrap();
    ok(run(cache.path(),Some(&f.url()), &["packs","sync"]));
    let path=cache.path().join("CURRENT");
    let mut meta=pointer(cache.path()); meta["schema_version"]=json!(99);
    fs::write(&path,meta.to_string()).unwrap();
    let before=fs::read(&path).unwrap();
    let o=run(cache.path(),Some(&f.url()), &["packs","sync"]);
    assert_eq!(o.status.code(),Some(2),"{}",String::from_utf8_lossy(&o.stdout));
    assert_eq!(fs::read(&path).unwrap(),before);
}

#[test]
fn unsupported_metadata_version_is_not_accepted() {
    let cache=TempDir::new().unwrap(); let export=TempDir::new().unwrap(); legacy(export.path());
    let path=export.path().join("silverplate-copy.json");
    let mut meta:Value=serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    meta["schema_version"]=json!(99); fs::write(path,meta.to_string()).unwrap();
    let o=run(cache.path(),None,&["packs","import",export.path().to_str().unwrap()]);
    assert_eq!(o.status.code(),Some(2)); assert!(!cache.path().join("CURRENT").exists());
}
