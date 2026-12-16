use std::{fs::{self, OpenOptions}, path::Path, process::{Child, Command, Stdio}, thread, time::{Duration, Instant}};
use fs2::FileExt;
use serde_json::Value;
use tempfile::TempDir;
mod common;
use common::fake_gitlab::FakeGitlab;
const BIN: &str = env!("CARGO_BIN_EXE_silverplate");
fn repo() -> FakeGitlab {
    let f=FakeGitlab::start("demo/lists"); f.set_head(&"a".repeat(40));
    f.put_file("config.toml", b"default_packs=[\"packs/demo\"]\n");
    f.put_file("packs/demo/pack.toml",b"name=\"demo\"\nlists=[\"terms.csv\"]\n");
    f.put_file("packs/demo/terms.csv",b"term,gloss,action\nword,plain,replace\n"); f
}
fn command(cache: &Path, url: &str) -> Command {
    let mut c=Command::new(BIN);
    c.current_dir(cache).env_remove("SILVERPLATE_PACKS_OFFLINE").env_remove("SILVERPLATE_CURL")
        .env("SILVERPLATE_CACHE_DIR",cache).env("SILVERPLATE_PACKS_URL",url)
        .env("SILVERPLATE_PACKS_TOKEN","test-token").env("XDG_STATE_HOME",cache.join("state")).env("NO_PROXY","*"); c
}
struct ChildGuard(Child);
impl Drop for ChildGuard { fn drop(&mut self) { let _=self.0.kill(); let _=self.0.wait(); } }
fn finish(child: &mut Child, limit: Duration) -> std::process::ExitStatus {
    let end=Instant::now()+limit;
    loop { if let Some(s)=child.try_wait().unwrap() { return s; }
        assert!(Instant::now()<end,"child timed out"); thread::sleep(Duration::from_millis(10)); }
}
fn current(cache:&Path)->Value { serde_json::from_slice(&fs::read(cache.join("CURRENT")).unwrap()).unwrap() }

#[test]
fn sync_waits_before_head_fetch_and_observes_new_state() {
    let f=repo(); let cache=TempDir::new().unwrap();
    let lock=OpenOptions::new().read(true).write(true).create(true).truncate(false).open(cache.path().join("CACHE.lock")).unwrap();
    lock.lock_exclusive().unwrap();
    let mut child=ChildGuard(command(cache.path(),&f.url()).args(["packs","sync"]).stdout(Stdio::null()).spawn().unwrap());
    // Bound the observation window; a failed implementation exits or contacts the fake server.
    thread::sleep(Duration::from_millis(250));
    assert!(child.0.try_wait().unwrap().is_none(),"sync bypassed the writer lock");
    assert!(f.requests().is_empty(),"head was requested outside the transaction");
    f.set_head(&"b".repeat(40));
    FileExt::unlock(&lock).unwrap();
    assert!(finish(&mut child.0,Duration::from_secs(5)).success());
    assert_eq!(current(cache.path())["commit"],"b".repeat(40));
}

#[test]
fn busy_cache_fails_without_modifying_current() {
    let f=repo(); let cache=TempDir::new().unwrap();
    assert!(command(cache.path(),&f.url()).args(["packs","sync"]).output().unwrap().status.success());
    let before=fs::read(cache.path().join("CURRENT")).unwrap();
    let lock=OpenOptions::new().read(true).write(true).create(true).truncate(false).open(cache.path().join("CACHE.lock")).unwrap();
    lock.lock_exclusive().unwrap();
    let stderr=tempfile::NamedTempFile::new().unwrap();
    let mut child=ChildGuard(command(cache.path(),&f.url()).args(["packs","sync"]).stdout(Stdio::null()).stderr(stderr.reopen().unwrap()).spawn().unwrap());
    let started=Instant::now();
    assert_eq!(finish(&mut child.0,Duration::from_secs(15)).code(),Some(2));
    assert!(started.elapsed()>=Duration::from_secs(9));
    assert!(fs::read_to_string(stderr.path()).unwrap().contains("cache is busy"));
    assert_eq!(before,fs::read(cache.path().join("CURRENT")).unwrap());
}

#[test]
fn import_rechecks_current_after_a_competing_writer_finishes() {
    let f=repo(); let cache=TempDir::new().unwrap();
    assert!(command(cache.path(),&f.url()).args(["packs","sync"]).output().unwrap().status.success());
    let export=cache.path().join("out");
    assert!(command(cache.path(),&f.url()).args(["packs","export",export.to_str().unwrap()]).output().unwrap().status.success());
    let lock=OpenOptions::new().read(true).write(true).create(true).truncate(false).open(cache.path().join("CACHE.lock")).unwrap();
    lock.lock_exclusive().unwrap();
    let mut child=ChildGuard(command(cache.path(),&f.url()).args(["packs","import",export.to_str().unwrap()]).stdout(Stdio::null()).spawn().unwrap());
    thread::sleep(Duration::from_millis(250));
    assert!(child.0.try_wait().unwrap().is_none(),"import did not wait for the transaction");
    // Simulate a competing writer's already-validated newer pointer while owning the lock.
    let p=cache.path().join("CURRENT");
    let mut pointer=current(cache.path()); pointer["checked_at"]=serde_json::json!(4_000_000_000u64);
    fs::write(&p,pointer.to_string()).unwrap();
    FileExt::unlock(&lock).unwrap();
    assert!(finish(&mut child.0,Duration::from_secs(5)).success());
    assert_eq!(current(cache.path())["checked_at"],4_000_000_000u64);
}

#[test]
fn lock_holder_helper() {
    let Ok(path)=std::env::var("SP_TEST_LOCK_HOME") else { return };
    let home=Path::new(&path);
    let lock=OpenOptions::new().read(true).write(true).create(true).truncate(false).open(home.join("CACHE.lock")).unwrap();
    lock.lock_exclusive().unwrap(); fs::write(home.join("ready"),"").unwrap();
    loop { thread::sleep(Duration::from_secs(1)); }
}

#[test]
fn process_death_releases_lock_without_deleting_file() {
    let f=repo(); let cache=TempDir::new().unwrap();
    let mut holder=ChildGuard(Command::new(std::env::current_exe().unwrap()).args(["--exact","lock_holder_helper","--nocapture"])
        .env("SP_TEST_LOCK_HOME",cache.path()).stdout(Stdio::null()).spawn().unwrap());
    let deadline=Instant::now()+Duration::from_secs(5);
    while !cache.path().join("ready").exists() { assert!(Instant::now()<deadline); thread::sleep(Duration::from_millis(10)); }
    holder.0.kill().unwrap(); holder.0.wait().unwrap();
    assert!(cache.path().join("CACHE.lock").exists());
    let mut child=ChildGuard(command(cache.path(),&f.url()).args(["packs","sync"]).stdout(Stdio::null()).spawn().unwrap());
    assert!(finish(&mut child.0,Duration::from_secs(5)).success());
}

#[test]
fn old_snapshot_survives_later_promotions() {
    let f=repo(); let cache=TempDir::new().unwrap();
    assert!(command(cache.path(),&f.url()).args(["packs","sync"]).output().unwrap().status.success());
    fn files(root:&Path)->Vec<std::path::PathBuf> {
        let mut out=vec![];
        for e in fs::read_dir(root).unwrap().flatten() { if e.path().is_dir(){out.extend(files(&e.path()));} else if e.file_name()=="terms.csv" {out.push(e.path());} } out
    }
    let path=files(cache.path()).pop().unwrap(); let before=fs::read(&path).unwrap();
    for head in ["b","c","d"] { f.set_head(&head.repeat(40));
        assert!(command(cache.path(),&f.url()).args(["packs","sync"]).output().unwrap().status.success()); }
    assert_eq!(fs::read(path).expect("reader snapshot deleted"),before);
}
