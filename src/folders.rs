//! Where the MCP server reads from: the user folder (the writer's own rows and packs), and,
//! when one is given, a lists folder that holds the word lists (the Claude Desktop
//! extension's own folder, never written to).

use std::path::{Path, PathBuf};

use crate::lists::{self, ListError, ListOptions, Loaded};
use crate::remote;

/// The folders one MCP server reads.
#[derive(Clone, Debug)]
pub(crate) struct Folders {
    /// The user folder: `$XDG_CONFIG_HOME/silverplate`. Without a lists folder it holds
    /// everything, as it always has.
    pub user: PathBuf,
    /// The lists folder given with `--lists-dir`: `config.toml` and the packs. Read-only.
    pub lists: Option<PathBuf>,
}

impl Folders {
    /// Everything in the user folder (or the packs repo's copy), as before `--lists-dir`.
    pub(crate) fn local(user: PathBuf) -> Folders {
        Folders { user, lists: None }
    }

    /// The word lists from `lists`; the writer's own rows and packs from `user`.
    pub(crate) fn with_lists(user: PathBuf, lists: PathBuf) -> Folders {
        Folders { user, lists: Some(lists) }
    }

    /// Where the writer's own rows are kept.
    pub(crate) fn personal_dir(&self) -> PathBuf {
        self.user.join("personal")
    }

    /// Where the writer's own packs are kept.
    pub(crate) fn own_packs_dir(&self) -> PathBuf {
        self.personal_dir().join("packs")
    }

    /// The folder `config.toml`, the packs and the readers are read from, with the warnings
    /// that go with it: the lists folder as given; without one, the user folder or the packs
    /// repo's copy (`remote::resolve_dir`).
    pub(crate) fn lists_dir(&self) -> Result<(PathBuf, Vec<String>), ListError> {
        match &self.lists {
            Some(dir) => Ok((dir.clone(), Vec::new())),
            None => remote::resolve_dir(&self.user),
        }
    }

    /// Loads the lists for `opts`, whose `config_dir` is set here: with a lists folder
    /// `lists::load` on it, never the packs repo; without one `remote::load` on the user
    /// folder, as before.
    pub(crate) fn load(&self, mut opts: ListOptions) -> Result<Loaded, ListError> {
        match &self.lists {
            Some(dir) => {
                opts.config_dir = dir.clone();
                lists::load(&opts)
            }
            None => {
                opts.config_dir = self.user.clone();
                remote::load(opts)
            }
        }
    }

    /// Whether `suggest_term` takes the sending road: never with a lists folder; otherwise
    /// whenever the environment does not say local mode (the sending road itself answers
    /// "Not sent" in copy-only mode or with a broken setting, as before).
    pub(crate) fn sends_suggestions(&self, env: &dyn Fn(&str) -> Option<String>) -> bool {
        self.lists.is_none()
            && !matches!(remote::config::from_env(env), Ok(remote::config::Mode::Local))
    }
}

/// A lists folder is an existing folder holding `config.toml`.
pub(crate) fn check_lists_dir(dir: &Path) -> Result<(), String> {
    let config = dir.join("config.toml");
    if config.is_file() {
        Ok(())
    } else {
        Err(format!(
            "--lists-dir {}: not a lists folder (no {})",
            dir.display(),
            config.display()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn local_folders_read_the_user_folder() {
        let f = Folders::local(PathBuf::from("/u"));
        assert_eq!(f.lists_dir().unwrap().0, PathBuf::from("/u")); // unit tests see no packs vars
        assert_eq!(f.personal_dir(), PathBuf::from("/u/personal"));
        assert_eq!(f.own_packs_dir(), PathBuf::from("/u/personal/packs"));
    }

    #[test]
    fn a_lists_folder_is_used_as_given() {
        let f = Folders::with_lists(PathBuf::from("/u"), PathBuf::from("/x/lists"));
        assert_eq!(f.lists_dir().unwrap(), (PathBuf::from("/x/lists"), vec![]));
        assert_eq!(f.personal_dir(), PathBuf::from("/u/personal"));
    }

    #[test]
    fn suggestions_are_never_sent_with_a_lists_folder() {
        let env = |k: &str| match k {
            "SILVERPLATE_PACKS_URL" => Some("https://example.invalid/g/packs".to_string()),
            "SILVERPLATE_PACKS_TOKEN" => Some("t".to_string()),
            "SILVERPLATE_CACHE_DIR" => Some("/tmp/c".to_string()),
            _ => None,
        };
        assert!(!Folders::with_lists("/u".into(), "/l".into()).sends_suggestions(&env));
        assert!(Folders::local("/u".into()).sends_suggestions(&env));
        assert!(!Folders::local("/u".into()).sends_suggestions(&|_| None));
    }

    #[test]
    fn a_lists_folder_needs_its_config() {
        let t = tempfile::TempDir::new().unwrap();
        assert!(check_lists_dir(t.path()).unwrap_err().contains("config.toml"));
        std::fs::write(t.path().join("config.toml"), "default_packs = []\n").unwrap();
        assert!(check_lists_dir(t.path()).is_ok());
    }
}
