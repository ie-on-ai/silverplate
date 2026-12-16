//! Process-shared cache writer lock. Never unlink the lock file.
use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use fs2::FileExt;

pub struct CacheLock(File);

impl CacheLock {
    pub fn acquire(root: &Path) -> Result<Self, String> {
        fs::create_dir_all(root).map_err(|e| format!("cannot create cache: {e}"))?;
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(false)
            .open(root.join("CACHE.lock")).map_err(|e| format!("cannot open cache lock: {e}"))?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match file.try_lock_exclusive() {
                Ok(()) => return Ok(Self(file)),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline { return Err("packs cache is busy; try again".into()); }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(e) => return Err(format!("cannot lock packs cache: {e}")),
            }
        }
    }
}
impl Drop for CacheLock {
    fn drop(&mut self) { let _ = FileExt::unlock(&self.0); }
}
