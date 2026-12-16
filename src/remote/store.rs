//! The local copy of the packs project: snapshots on disk, an atomic
//! `CURRENT` pointer, and export/import for a PC that can never reach GitLab.
//!
//! Layout under the root: `snapshots/<commit>/` (the files), `CURRENT` (JSON
//! `{"commit","fetched_at","checked_at"}`, replaced by temp-and-rename) and
//! `staging-*/` (half-built folders, ignored and cleaned up).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use super::config::format_date;
use super::identity::SourceIdentity;

const CURRENT_FILE: &str = "CURRENT";
const EXPORT_FILE: &str = "silverplate-copy.json";
const SNAPSHOTS: &str = "snapshots";
const TOUCH_INTERVAL_SECS: u64 = 3600;
const STAGING_MAX_AGE: Duration = Duration::from_secs(3600);

static STAGING_COUNTER: AtomicU64 = AtomicU64::new(0);

/// One snapshot of the packs project and when it was fetched and last confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    /// The commit id; always hex, so it can never name a folder outside `snapshots/`.
    pub commit: String,
    pub source: Option<SourceIdentity>,
    /// The snapshot folder (a valid config folder).
    pub dir: PathBuf,
    /// When the files were downloaded (epoch seconds).
    pub fetched_at: u64,
    /// The last time GitLab confirmed this commit as `main` (epoch seconds).
    pub checked_at: u64,
}

/// What `import` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportOutcome {
    /// The export is now the current copy.
    Imported(Copy),
    /// The current copy was confirmed more recently; nothing changed.
    KeptNewer(Copy),
}

/// The copies under one cache folder.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
    source: Option<SourceIdentity>,
}

pub struct StoreTransaction<'a> {
    store: &'a Store,
    _lock: super::lock::CacheLock,
}

#[derive(Serialize, Deserialize)]
struct Pointer {
    #[serde(default)]
    schema_version: Option<u32>,
    #[serde(default)]
    source: Option<SourceIdentity>,
    commit: String,
    fetched_at: u64,
    checked_at: u64,
}

impl Pointer {
    fn validate(&self) -> Result<(), String> {
        if !matches!(self.schema_version, None | Some(2)) {
            return Err("unsupported packs metadata schema version".into());
        }
        if self.schema_version.is_none() && self.source.is_some() {
            return Err("packs source requires metadata schema version 2".into());
        }
        if !is_hex(&self.commit) { return Err("commit id is not hex".into()); }
        Ok(())
    }
}

fn is_hex(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("bad file name {}", path.display()))?;
    let tmp = path.with_file_name(format!("{name}.tmp-{}", std::process::id()));
    fs::write(&tmp, bytes).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("cannot replace {}: {e}", path.display())
    })
}

fn copy_tree(from: &Path, to: &Path, skip_export_file: bool) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("cannot create {}: {e}", to.display()))?;
    let entries = fs::read_dir(from).map_err(|e| format!("cannot read {}: {e}", from.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot read {}: {e}", from.display()))?;
        let name = entry.file_name();
        if skip_export_file && name == EXPORT_FILE {
            continue;
        }
        let kind = entry
            .file_type()
            .map_err(|e| format!("cannot read {}: {e}", entry.path().display()))?;
        let target = to.join(&name);
        if kind.is_dir() {
            copy_tree(&entry.path(), &target, false)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)
                .map_err(|e| format!("cannot copy {}: {e}", entry.path().display()))?;
        }
    }
    Ok(())
}

/// Compare complete immutable trees before reusing a pre-existing commit directory.
fn trees_equal(a: &Path, b: &Path) -> Result<bool, String> {
    let entries = |dir: &Path| -> Result<Vec<std::ffi::OsString>, String> {
        let mut names = fs::read_dir(dir).map_err(|e| format!("cannot read snapshot: {e}"))?
            .map(|e| e.map(|e| e.file_name()).map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        names.sort();
        Ok(names)
    };
    let names = entries(a)?;
    if names != entries(b)? { return Ok(false); }
    for name in names {
        let x = a.join(&name);
        let y = b.join(&name);
        let xt = fs::symlink_metadata(&x).map_err(|e| e.to_string())?.file_type();
        let yt = fs::symlink_metadata(&y).map_err(|e| e.to_string())?.file_type();
        if xt.is_dir() && yt.is_dir() {
            if !trees_equal(&x, &y)? { return Ok(false); }
        } else if xt.is_file() && yt.is_file() {
            if fs::read(x).map_err(|e| e.to_string())? != fs::read(y).map_err(|e| e.to_string())? {
                return Ok(false);
            }
        } else { return Ok(false); }
    }
    Ok(true)
}

fn is_empty_or_missing(dir: &Path) -> Result<bool, String> {
    if !dir.exists() {
        return Ok(true);
    }
    let mut it = fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    Ok(it.next().is_none())
}

impl Store {
    /// A store rooted at `root` (created on first write).
    pub fn new(root: PathBuf) -> Store {
        Store { root, source: None }
    }

    pub fn for_source(root: PathBuf, source: SourceIdentity) -> Store {
        Store { root, source: Some(source) }
    }

    fn snapshots_for(&self, source: Option<&SourceIdentity>) -> PathBuf {
        match source {
            Some(s) => self.root.join("snapshots-v2").join(s.namespace()),
            None => self.root.join(SNAPSHOTS),
        }
    }

    fn snapshots_dir(&self) -> PathBuf { self.snapshots_for(self.source.as_ref()) }

    pub fn transaction(&self) -> Result<StoreTransaction<'_>, String> {
        let lock = super::lock::CacheLock::acquire(&self.root)?;
        self.clean_staging();
        Ok(StoreTransaction { store: self, _lock: lock })
    }

    pub fn source_matches(&self, source: Option<&SourceIdentity>) -> bool {
        self.source.as_ref().is_none_or(|expected| source == Some(expected))
    }

    fn compatible(&self, source: Option<&SourceIdentity>) -> Result<(), String> {
        if let Some(expected) = &self.source {
            if source != Some(expected) {
                return Err("packs cache source is unknown or differs from the configured source; sync online or use a separate SILVERPLATE_CACHE_DIR".into());
            }
        }
        Ok(())
    }

    fn pointer_path(&self) -> PathBuf {
        self.root.join(CURRENT_FILE)
    }

    fn write_pointer(&self, commit: &str, fetched_at: u64, checked_at: u64) -> Result<(), String> {
        let p = Pointer {
            schema_version: Some(2),
            source: self.source.clone(),
            commit: commit.to_string(),
            fetched_at,
            checked_at,
        };
        let json = serde_json::to_vec(&p).map_err(|e| e.to_string())?;
        write_atomic(&self.pointer_path(), &json)
    }

    /// The current copy, or `None` when there is none or it is damaged (a
    /// damaged copy is "no copy", never a partial one). Also removes
    /// staging folders are cleaned only while holding a writer transaction.
    pub fn current(&self) -> Option<Copy> {
        self.read_current().ok().flatten()
    }

    /// Read metadata without hiding an invalid schema or a wrong source.
    pub fn read_current(&self) -> Result<Option<Copy>, String> {
        let copy = self.read_any_current()?;
        if let Some(c) = &copy { self.compatible(c.source.as_ref())?; }
        Ok(copy)
    }

    pub fn read_any_current(&self) -> Result<Option<Copy>, String> {
        let text = match fs::read_to_string(self.pointer_path()) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("cannot read packs CURRENT".into()),
        };
        let p: Pointer = serde_json::from_str(&text)
            .map_err(|_| "invalid packs CURRENT metadata".to_string())?;
        p.validate()?;
        let dir = self.snapshots_for(p.source.as_ref()).join(&p.commit);
        if !dir.is_dir() { return Ok(None); }
        Ok(Some(Copy {
            commit: p.commit,
            source: p.source,
            dir,
            fetched_at: p.fetched_at,
            checked_at: p.checked_at,
        }))
    }

    fn clean_staging(&self) {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !name.to_string_lossy().starts_with("staging-") {
                continue;
            }
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| SystemTime::now().duration_since(t).ok())
                .is_some_and(|age| age > STAGING_MAX_AGE);
            if old {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }

    /// A fresh, empty `staging-<pid>-<n>` folder.
    fn staging(&self) -> Result<PathBuf, String> {
        fs::create_dir_all(&self.root)
            .map_err(|e| format!("cannot create {}: {e}", self.root.display()))?;
        loop {
            let n = STAGING_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = self
                .root
                .join(format!("staging-{}-{n}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("cannot create {}: {e}", dir.display())),
            }
        }
    }

    /// Makes `staged` the snapshot of `commit` and the current copy. If the
    /// snapshot already exists the other process won: `staged` is deleted and
    /// the existing folder is used. Older snapshots are retained for readers.
    fn promote(
        &self,
        staged: &Path,
        commit: &str,
        fetched_at: u64,
        checked_at: u64,
    ) -> Result<Copy, String> {
        if !is_hex(commit) {
            return Err("commit id is not hex".to_string());
        }
        let snaps = self.snapshots_dir();
        fs::create_dir_all(&snaps)
            .map_err(|e| format!("cannot create {}: {e}", snaps.display()))?;
        let dir = snaps.join(commit);
        if dir.exists() {
            if !crate::lists::verify_config(&dir).is_empty() || !trees_equal(&dir, staged)? {
                return Err("existing snapshot is damaged; use a separate cache directory".into());
            }
            let _ = fs::remove_dir_all(staged);
        } else if let Err(e) = fs::rename(staged, &dir) {
            if dir.exists() {
                let _ = fs::remove_dir_all(staged);
            } else {
                return Err(format!("cannot move the copy into place: {e}"));
            }
        }
        self.write_pointer(commit, fetched_at, checked_at)?;
        Ok(Copy {
            commit: commit.to_string(),
            source: self.source.clone(),
            dir,
            fetched_at,
            checked_at,
        })
    }

    /// Raises `checked_at` in `CURRENT`, only when the old one is more than an
    /// hour older (avoids a write per call). The pointer is re-read first: if
    /// another process has promoted a different commit since `copy` was read,
    /// nothing is written, so a stale caller can never roll the copy back.
    fn touch_checked(&self, copy: &Copy, now: u64) -> Result<(), String> {
        let Some(p) = fs::read_to_string(self.pointer_path())
            .ok()
            .and_then(|t| serde_json::from_str::<Pointer>(&t).ok())
        else {
            return Ok(());
        };
        if p.validate().is_err() || p.source != copy.source || p.commit != copy.commit || now <= p.checked_at.saturating_add(TOUCH_INTERVAL_SECS) {
            return Ok(());
        }
        self.compatible(p.source.as_ref())?;
        let store = Store { root: self.root.clone(), source: p.source };
        store.write_pointer(&p.commit, p.fetched_at, now)
    }

    /// Copies the snapshot into `out` plus `silverplate-copy.json`. `out`
    /// must not exist or be empty.
    pub fn export(&self, copy: &Copy, out: &Path) -> Result<(), String> {
        self.compatible(copy.source.as_ref())?;
        if !is_empty_or_missing(out)? {
            return Err(format!("{} is not empty", out.display()));
        }
        copy_tree(&copy.dir, out, false)?;
        let p = Pointer {
            schema_version: Some(2),
            source: copy.source.clone(),
            commit: copy.commit.clone(),
            fetched_at: copy.fetched_at,
            checked_at: copy.checked_at,
        };
        let json = serde_json::to_vec_pretty(&p).map_err(|e| e.to_string())?;
        fs::write(out.join(EXPORT_FILE), json)
            .map_err(|e| format!("cannot write {EXPORT_FILE}: {e}"))
    }

    /// Reads `silverplate-copy.json` from an export folder.
    pub fn read_export(dir: &Path) -> Result<Copy, String> {
        let path = dir.join(EXPORT_FILE);
        let text = fs::read_to_string(&path).map_err(|e| {
            format!(
                "{} is not an export folder ({EXPORT_FILE}: {e})",
                dir.display()
            )
        })?;
        let p: Pointer =
            serde_json::from_str(&text).map_err(|e| format!("{EXPORT_FILE} is damaged: {e}"))?;
        p.validate()?;
        Ok(Copy {
            commit: p.commit,
            source: p.source,
            dir: dir.to_path_buf(),
            fetched_at: p.fetched_at,
            checked_at: p.checked_at,
        })
    }

    /// Imports an export folder: copies the files into a staging folder, runs
    /// `verify` on it and promotes with the export's own dates. A current copy
    /// confirmed more recently than the export is kept.
    fn import_locked(
        &self,
        exported: &Path,
        verify: &dyn Fn(&Path) -> Result<(), String>,
    ) -> Result<ImportOutcome, String> {
        let info = Store::read_export(exported)?;
        self.compatible(info.source.as_ref())?;
        if let Some(cur) = Store::new(self.root.clone()).read_current()? {
            if cur.source.is_some() && cur.source != info.source {
                return Err("import source differs from the cache source; use a separate SILVERPLATE_CACHE_DIR".into());
            }
            if cur.source == info.source && cur.checked_at > info.checked_at {
                return Ok(ImportOutcome::KeptNewer(cur));
            }
        }
        let staged = self.staging()?;
        let result = copy_tree(exported, &staged, true).and_then(|()| verify(&staged));
        if let Err(e) = result {
            let _ = fs::remove_dir_all(&staged);
            return Err(format!(
                "the export (lists from {}) was not imported: {e}",
                format_date(info.checked_at)
            ));
        }
        let target = Store { root: self.root.clone(), source: info.source };
        let copy = target.promote(&staged, &info.commit, info.fetched_at, info.checked_at)?;
        Ok(ImportOutcome::Imported(copy))
    }
}

impl StoreTransaction<'_> {
    pub fn read_any_current(&self) -> Result<Option<Copy>, String> { self.store.read_any_current() }
    pub fn source_matches(&self, source: Option<&SourceIdentity>) -> bool { self.store.source_matches(source) }
    pub fn staging(&self) -> Result<PathBuf, String> { self.store.staging() }
    pub fn promote(&self, staged: &Path, commit: &str, fetched_at: u64, checked_at: u64) -> Result<Copy, String> {
        self.store.promote(staged, commit, fetched_at, checked_at)
    }
    pub fn touch_checked(&self, copy: &Copy, now: u64) -> Result<(), String> {
        self.store.touch_checked(copy, now)
    }
    pub fn import(&self, exported: &Path, verify: &dyn Fn(&Path) -> Result<(), String>) -> Result<ImportOutcome, String> {
        self.store.import_locked(exported, verify)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use tempfile::TempDir;

    fn staged_with(store: &Store, files: &[(&str, &str)]) -> PathBuf {
        let dir = store.staging().unwrap();
        for (name, body) in files {
            let p = dir.join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        }
        dir
    }

    fn promoted(store: &Store, commit: &str, at: u64) -> Copy {
        let s = staged_with(
            store,
            &[("config.toml", commit), ("packs/a/words.csv", "x")],
        );
        store.promote(&s, commit, at, at).unwrap()
    }

    #[test]
    fn no_current_file_is_no_copy() {
        let t = TempDir::new().unwrap();
        assert!(Store::new(t.path().to_path_buf()).current().is_none());
    }

    #[test]
    fn a_damaged_current_is_no_copy() {
        let t = TempDir::new().unwrap();
        let store = Store::new(t.path().to_path_buf());
        fs::write(t.path().join("CURRENT"), "garbage {").unwrap();
        assert!(store.current().is_none());
        fs::write(
            t.path().join("CURRENT"),
            r#"{"commit":"abc123","fetched_at":1,"checked_at":1}"#,
        )
        .unwrap();
        assert!(store.current().is_none());
    }

    #[test]
    fn promote_makes_the_copy_current_and_preserves_prior_snapshots() {
        let t = TempDir::new().unwrap();
        let store = Store::new(t.path().to_path_buf());
        promoted(&store, "a1", 10);
        promoted(&store, "b2", 20);
        let c = promoted(&store, "c3", 30);
        assert_eq!(store.current().unwrap(), c);
        assert_eq!(store.current().unwrap().commit, "c3");
        let mut names: Vec<String> = fs::read_dir(t.path().join("snapshots"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec!["a1", "b2", "c3"]);
        assert!(c.dir.join("packs/a/words.csv").is_file());
    }

    #[test]
    fn a_crash_before_promote_leaves_the_old_copy_whole() {
        let t = TempDir::new().unwrap();
        let store = Store::new(t.path().to_path_buf());
        let a = promoted(&store, "a1", 10);
        let stray = staged_with(&store, &[("config.toml", "half")]);
        let cur = store.current().unwrap();
        assert_eq!(cur, a);
        assert!(cur.dir.join("config.toml").is_file());
        assert!(cur.dir.join("packs/a/words.csv").is_file());
        assert!(stray.exists(), "a fresh staging folder is left alone");
    }

    #[test]
    fn a_commit_id_must_be_hex() {
        let t = TempDir::new().unwrap();
        let store = Store::new(t.path().to_path_buf());
        for bad in ["../x", "a/b", ""] {
            let s = staged_with(&store, &[("f", "x")]);
            assert!(store.promote(&s, bad, 1, 1).is_err(), "{bad:?}");
        }
        assert!(!t.path().join("snapshots").exists());
        assert!(!t.path().join("x").exists());
        assert!(store.current().is_none());
        fs::create_dir_all(t.path().join("snapshots")).unwrap();
        fs::write(
            t.path().join("CURRENT"),
            r#"{"commit":"../snapshots","fetched_at":1,"checked_at":1}"#,
        )
        .unwrap();
        assert!(store.current().is_none());
    }

    #[test]
    fn touch_checked_writes_only_after_an_hour() {
        let t = TempDir::new().unwrap();
        let store = Store::new(t.path().to_path_buf());
        let c = promoted(&store, "a1", 1000);
        let before = fs::read(t.path().join("CURRENT")).unwrap();
        store.touch_checked(&c, 1000 + 3600).unwrap();
        assert_eq!(fs::read(t.path().join("CURRENT")).unwrap(), before);
        store.touch_checked(&c, 1000 + 3601).unwrap();
        let cur = store.current().unwrap();
        assert_eq!(cur.checked_at, 4601);
        assert_eq!(cur.fetched_at, 1000);
    }

    #[test]
    fn export_then_import_round_trips_on_another_store() {
        let a = TempDir::new().unwrap();
        let b = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let sa = Store::new(a.path().to_path_buf());
        let sb = Store::new(b.path().to_path_buf());
        let c = promoted(&sa, "a1b2c3", 500);
        let out_dir = out.path().join("export");
        sa.export(&c, &out_dir).unwrap();
        assert!(out_dir.join("silverplate-copy.json").is_file());
        let verified = Cell::new(false);
        let verify = |p: &Path| {
            verified.set(true);
            assert!(p
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("staging-"));
            assert!(p.join("config.toml").is_file());
            Ok(())
        };
        let ImportOutcome::Imported(got) = sb.transaction().unwrap().import(&out_dir, &verify).unwrap() else {
            panic!("expected Imported");
        };
        assert!(verified.get());
        assert_eq!(got.commit, "a1b2c3");
        assert_eq!((got.fetched_at, got.checked_at), (500, 500));
        assert_eq!(sb.current().unwrap(), got);
        assert_eq!(
            fs::read_to_string(got.dir.join("config.toml")).unwrap(),
            "a1b2c3"
        );
        assert!(got.dir.join("packs/a/words.csv").is_file());
        assert!(!got.dir.join("silverplate-copy.json").exists());
    }

    #[test]
    fn a_failing_verify_aborts_the_import_and_keeps_the_old_copy() {
        let a = TempDir::new().unwrap();
        let b = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let sa = Store::new(a.path().to_path_buf());
        let sb = Store::new(b.path().to_path_buf());
        let c = promoted(&sa, "b2", 900);
        let out_dir = out.path().join("export");
        sa.export(&c, &out_dir).unwrap();
        let old = promoted(&sb, "a1", 100);
        let verify = |_: &Path| Err("broken list".to_string());
        let err = sb.transaction().unwrap().import(&out_dir, &verify).unwrap_err();
        assert!(err.contains("broken list"));
        assert_eq!(sb.current().unwrap(), old);
        assert!(!b.path().join("snapshots/b2").exists());
    }

    #[test]
    fn an_older_import_does_not_replace_a_newer_copy() {
        let a = TempDir::new().unwrap();
        let b = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let sa = Store::new(a.path().to_path_buf());
        let sb = Store::new(b.path().to_path_buf());
        let old = promoted(&sa, "a1", 100);
        let out_dir = out.path().join("export");
        sa.export(&old, &out_dir).unwrap();
        let newer = promoted(&sb, "b2", 200);
        let outcome = sb.transaction().unwrap().import(&out_dir, &|_| Ok(())).unwrap();
        assert_eq!(outcome, ImportOutcome::KeptNewer(newer.clone()));
        assert_eq!(sb.current().unwrap(), newer);
    }

    #[test]
    fn export_refuses_a_folder_that_is_not_empty() {
        let a = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let sa = Store::new(a.path().to_path_buf());
        let c = promoted(&sa, "a1", 1);
        fs::write(out.path().join("keep.txt"), "x").unwrap();
        assert!(sa.export(&c, out.path()).is_err());
        assert!(!out.path().join("silverplate-copy.json").exists());
    }

    #[test]
    fn a_stale_touch_does_not_roll_current_back() {
        let t = TempDir::new().unwrap();
        let store = Store::new(t.path().to_path_buf());
        let a = promoted(&store, "a1", 1000);
        let b = promoted(&store, "b2", 2000);
        store.touch_checked(&a, 1000 + 7200).unwrap();
        assert_eq!(store.current().unwrap(), b);
    }

    #[test]
    fn an_export_with_a_path_like_commit_is_refused() {
        let t = TempDir::new().unwrap();
        let store = Store::new(t.path().join("store"));
        for bad in ["../x", "a/b"] {
            let out = t.path().join("export");
            fs::create_dir_all(&out).unwrap();
            fs::write(out.join("config.toml"), "x").unwrap();
            fs::write(
                out.join("silverplate-copy.json"),
                format!(r#"{{"commit":"{bad}","fetched_at":1,"checked_at":1}}"#),
            )
            .unwrap();
            assert!(Store::read_export(&out).is_err(), "{bad}");
            assert!(store.transaction().unwrap().import(&out, &|_| Ok(())).is_err(), "{bad}");
            fs::remove_dir_all(&out).unwrap();
        }
        assert!(!t.path().join("store/snapshots").exists());
        assert!(!t.path().join("x").exists());
        assert!(store.current().is_none());
    }
}
