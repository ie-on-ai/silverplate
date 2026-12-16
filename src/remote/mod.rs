//! Shared word lists from a private GitLab packs project: configuration,
//! the local copy, the GitLab client and syncing, and the seam every list
//! load goes through.

pub mod config;
pub mod gitlab;
pub mod identity;
mod lock;
pub mod store;
pub mod suggestion;
pub mod sync;
#[cfg(test)]
pub(crate) mod test_http;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::lists::{self, ListError, ListOptions, Loaded};
use config::{Mode, RemoteConfig};
use gitlab::{CurlHttp, Gitlab};
use store::Store;
use sync::{Synced, Syncer};

/// How long GitLab is left alone after it could not be reached.
const RECHECK_FAILED: Duration = Duration::from_secs(30);

/// The process-wide syncer, so a long-running server keeps its throttle and
/// what it held back between calls.
struct Shared {
    /// The configuration and `recheck_ok` it was built from; another one rebuilds it.
    config: RemoteConfig,
    recheck_ok: Duration,
    syncer: Syncer<CurlHttp>,
}

impl Shared {
    fn built_from(&self, config: &RemoteConfig, recheck_ok: Duration) -> bool {
        let a = &self.config;
        self.recheck_ok == recheck_ok
            && a.base_url == config.base_url
            && a.project_path == config.project_path
            && a.token.expose() == config.token.expose()
            && a.cache_dir == config.cache_dir
            && a.curl == config.curl
    }
}

struct State {
    /// How long a GitLab answer is reused: zero for the CLI and MCP, a few
    /// seconds for the editor server (`set_recheck_ok`).
    recheck_ok: Duration,
    shared: Option<Shared>,
}

static STATE: Mutex<State> = Mutex::new(State {
    recheck_ok: Duration::ZERO,
    shared: None,
});

/// The lists for `opts`: with no packs repo configured, exactly `lists::load`.
/// Otherwise the config folder is the packs copy, checked against GitLab
/// first, and the copy's warnings come before the load's own. With no default
/// packs, no reader and no pack chosen by name (by the caller or the project
/// file) nothing is read from the config folder, so GitLab is not asked and no
/// copy is needed.
pub fn load(mut opts: ListOptions) -> Result<Loaded, ListError> {
    if !opts.default_packs && opts.reader.is_none() && opts.packs.is_empty() {
        let folder_chooses = match &opts.project_dir {
            Some(dir) => !lists::project_choices(dir)?.chosen_packs.is_empty(),
            None => false,
        };
        if !folder_chooses {
            return lists::load(&opts);
        }
    }
    let (dir, mut warnings) = resolve_dir(&opts.config_dir)?;
    opts.config_dir = dir;
    let mut loaded = lists::load(&opts)?;
    warnings.append(&mut loaded.warnings);
    loaded.warnings = warnings;
    Ok(loaded)
}

/// The public packs (`pack.toml` with `public = true`) of the lists `load` would read: those of
/// the packs copy in team mode, else of `config_dir`. Empty when the copy cannot be had.
pub(crate) fn public_packs_for_current(config_dir: &Path) -> Vec<lists::PublicPack> {
    match resolve_dir(config_dir) {
        Ok((dir, _)) => lists::public_packs(&dir),
        Err(_) => Vec::new(),
    }
}

/// The config folder to read and the warnings that go with it, without
/// loading: `config_dir` itself in local mode, else the packs copy.
pub fn resolve_dir(config_dir: &Path) -> Result<(PathBuf, Vec<String>), ListError> {
    let synced = match config::from_env(&env_var).map_err(ListError)? {
        Mode::Local => return Ok((config_dir.to_path_buf(), Vec::new())),
        Mode::CopyOnly { cache_dir } => sync::copy_only(&Store::new(cache_dir)),
        Mode::Remote(config) => shared_resolve(config),
    };
    synced
        .map(|s| (s.dir, s.warnings))
        .map_err(|e| ListError(e.0))
}

/// Opens an issue in the packs project, for `suggest_term`. Never throttled
/// and never touches the copy. The title and description are posted with the
/// token masked (a pasted sentence may hold it). The error is the whole
/// "Not sent: ..." text, free of the token.
pub fn create_issue(title: &str, description: &str, labels: &str) -> Result<gitlab::Issue, String> {
    let config = match config::from_env(&env_var) {
        Err(e) => return Err(format!("Not sent: {e}")),
        Ok(Mode::Local) => {
            return Err(
                "Not sent: no packs repo is configured on this PC (SILVERPLATE_PACKS_URL)."
                    .to_string(),
            )
        }
        Ok(Mode::CopyOnly { .. }) => {
            return Err("Not sent: this PC does not use GitLab (copy-only mode). \
                Nothing was saved; send it again from a PC that uses the packs repo."
                .to_string())
        }
        Ok(Mode::Remote(config)) => config,
    };
    let http = CurlHttp::new(config.curl.clone(), config.token.clone());
    let gitlab = Gitlab::new(http, &config.base_url, &config.project_id());
    let scrub = |text: &str| config.token.scrub(text);
    gitlab
        .create_issue(&scrub(title), &scrub(description), labels)
        .map_err(|e| match e {
            gitlab::GitlabError::Unreachable(_) => "Not sent: GitLab is not reachable. \
                Nothing was saved; send it again when GitLab can be reached."
                .to_string(),
            gitlab::GitlabError::Refused(_) => {
                "Not sent: GitLab refused the packs token.".to_string()
            }
            gitlab::GitlabError::Other(_) => {
                "Not sent: GitLab did not accept the suggestion. Nothing was saved.".to_string()
            }
        })
}

/// How long a GitLab answer is reused from now on (the editor server's few
/// seconds). Called once, before the first load.
pub fn set_recheck_ok(d: Duration) {
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    state.recheck_ok = d;
}

/// A syncer for `config`, over the system `curl`.
pub fn syncer(config: &RemoteConfig, recheck_ok: Duration) -> Result<Syncer<CurlHttp>, String> {
    let http = CurlHttp::new(config.curl.clone(), config.token.clone());
    let gitlab = Gitlab::new(http, &config.base_url, &config.project_id());
    Ok(Syncer::new(
        gitlab,
        Store::for_source(config.cache_dir.clone(), identity::SourceIdentity::from_config(config)?),
        config.token.clone(),
        recheck_ok,
        RECHECK_FAILED,
    ))
}

/// The process-wide syncer's answer, building it on first use (or when the
/// configuration changed).
fn shared_resolve(config: RemoteConfig) -> Result<Synced, sync::SyncError> {
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let recheck_ok = state.recheck_ok;
    let shared = match &mut state.shared {
        Some(s) if s.built_from(&config, recheck_ok) => s,
        slot => slot.insert(Shared {
            syncer: syncer(&config, recheck_ok).map_err(sync::SyncError)?,
            config,
            recheck_ok,
        }),
    };
    shared.syncer.resolve(now_epoch(), Instant::now())
}

/// A variable of the process environment. Unit tests see none, so they
/// never build the process-wide syncer or reach a GitLab.
fn env_var(key: &str) -> Option<String> {
    if cfg!(test) {
        return None;
    }
    std::env::var(key).ok()
}

/// The Unix time in seconds.
pub fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod public_tests {
    use super::*;

    #[test]
    fn public_packs_for_current_reads_the_local_folder_without_a_packs_repo() {
        let tmp = tempfile::TempDir::new().unwrap();
        let cfg = tmp.path();
        std::fs::create_dir_all(cfg.join("packs/a")).unwrap();
        std::fs::write(cfg.join("config.toml"), "default_packs = [\"packs/a\"]\n").unwrap();
        std::fs::write(
            cfg.join("packs/a/pack.toml"),
            "name = \"a\"\nlists = [\"t.csv\"]\npublic = true\n",
        )
        .unwrap();
        let found = public_packs_for_current(cfg);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "a");
    }
}
