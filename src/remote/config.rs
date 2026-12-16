//! Configuration of the shared word-list source, read from the environment.
//!
//! The environment is passed in as a `get` function so tests never read the
//! real process environment.

use std::fmt;
use std::path::PathBuf;

const URL_VAR: &str = "SILVERPLATE_PACKS_URL";
const TOKEN_VAR: &str = "SILVERPLATE_PACKS_TOKEN";
const OFFLINE_VAR: &str = "SILVERPLATE_PACKS_OFFLINE";

/// An access token that never prints: `Debug` and `Display` show `****`.
#[derive(Clone)]
pub struct Token(String);

impl Token {
    /// Wraps a token value.
    pub fn new(s: String) -> Token {
        Token(s)
    }

    /// The token itself, for the one place that sends it (the request header).
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// `text` with every occurrence of the token replaced by `****`.
    pub fn scrub(&self, text: &str) -> String {
        if self.0.is_empty() {
            return text.to_string();
        }
        text.replace(&self.0, "****")
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("****")
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("****")
    }
}

/// Where the shared lists come from and how to reach it.
#[derive(Debug, Clone)]
pub struct RemoteConfig {
    /// `scheme://host[:port]`, no trailing slash.
    pub base_url: String,
    /// The decoded project path, for example `acme/lists`.
    pub project_path: String,
    /// The access token.
    pub token: Token,
    /// Where the local copies live.
    pub cache_dir: PathBuf,
    /// The `curl` program (default `curl`).
    pub curl: String,
}

impl RemoteConfig {
    /// The project path with `/` written as `%2F`, as the GitLab API wants it.
    pub fn project_id(&self) -> String {
        self.project_path.replace('/', "%2F")
    }
}

/// How word lists are sourced.
#[derive(Debug, Clone)]
pub enum Mode {
    /// No URL and no token: the config folder is read as it is.
    Local,
    /// Lists come from the GitLab packs project, through a local copy.
    Remote(RemoteConfig),
    /// `SILVERPLATE_PACKS_OFFLINE=1`: only the newest imported copy is used.
    CopyOnly { cache_dir: PathBuf },
}

/// Reads the mode from the environment (`get` returns a variable's value).
/// An empty value counts as unset. A URL without a token, or the reverse, is
/// an error, never a silent local mode; so is an offline value other than
/// `1` or `0` (`true` would otherwise be ignored and GitLab asked).
pub fn from_env(get: &dyn Fn(&str) -> Option<String>) -> Result<Mode, String> {
    let var = |k: &str| get(k).filter(|v| !v.is_empty());
    match var(OFFLINE_VAR).as_deref() {
        None | Some("0") => {}
        Some("1") => {
            return Ok(Mode::CopyOnly {
                cache_dir: cache_dir(&var)?,
            })
        }
        // The value is not echoed: it may be a pasted secret.
        Some(_) => return Err(format!("{OFFLINE_VAR} must be 1 (copy only) or 0 (off)")),
    }
    let token = get(TOKEN_VAR)
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    if token
        .as_deref()
        .is_some_and(|t| t.chars().any(char::is_control))
    {
        return Err(format!(
            "{TOKEN_VAR} contains a control character (a line break or similar); \
             check how it was pasted"
        ));
    }
    let (url, token) = match (var(URL_VAR), token) {
        (None, None) => return Ok(Mode::Local),
        (Some(_), None) => return Err(format!("{TOKEN_VAR} is not set (needed with {URL_VAR})")),
        (None, Some(_)) => return Err(format!("{URL_VAR} is not set (needed with {TOKEN_VAR})")),
        (Some(u), Some(t)) => (u, t),
    };
    let (base_url, project_path) = split_url(&url)?;
    Ok(Mode::Remote(RemoteConfig {
        base_url,
        project_path,
        token: Token::new(token),
        cache_dir: cache_dir(&var)?,
        curl: var("SILVERPLATE_CURL").unwrap_or_else(|| "curl".to_string()),
    }))
}

/// Splits a project web URL into `scheme://host[:port]` and the project path.
/// The URL is not echoed in errors (it may carry credentials).
fn split_url(url: &str) -> Result<(String, String), String> {
    let bad = |why: &str| format!("{URL_VAR} is not a usable project URL: {why}");
    let (scheme, rest) = if let Some(r) = url.strip_prefix("http://") {
        ("http", r)
    } else if let Some(r) = url.strip_prefix("https://") {
        ("https", r)
    } else {
        return Err(bad("it must start with http:// or https://"));
    };
    if rest.contains(['?', '#']) {
        return Err(bad("it must not carry a query or a fragment"));
    }
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    if host.contains('@') {
        return Err(bad("it must not carry a user name or password"));
    }
    if host.is_empty() {
        return Err(bad("the host is missing"));
    }
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() < 2 || segments.iter().any(|s| s.is_empty()) {
        return Err(bad("it must end in group/project"));
    }
    Ok((format!("{scheme}://{host}"), segments.join("/")))
}

/// `SILVERPLATE_CACHE_DIR`, else `$XDG_DATA_HOME/silverplate`, else
/// `$LOCALAPPDATA/silverplate`, else `$HOME/.local/share/silverplate`.
fn cache_dir(var: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf, String> {
    if let Some(d) = var("SILVERPLATE_CACHE_DIR") {
        return Ok(PathBuf::from(d));
    }
    if let Some(d) = var("XDG_DATA_HOME") {
        return Ok(PathBuf::from(d).join("silverplate"));
    }
    if let Some(d) = var("LOCALAPPDATA") {
        return Ok(PathBuf::from(d).join("silverplate"));
    }
    if let Some(h) = var("HOME") {
        return Ok(PathBuf::from(h).join(".local/share/silverplate"));
    }
    Err("no place for the word-list copy: set SILVERPLATE_CACHE_DIR".to_string())
}

/// `YYYY-MM-DD` in UTC for a Unix time in seconds (civil-from-days arithmetic).
pub fn format_date(epoch_secs: u64) -> String {
    let z = (epoch_secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k: &str| map.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone())
    }

    fn remote(pairs: &[(&str, &str)]) -> RemoteConfig {
        match from_env(&env(pairs)).unwrap() {
            Mode::Remote(c) => c,
            _ => panic!("expected remote mode"),
        }
    }

    const URL: &str = "SILVERPLATE_PACKS_URL";
    const TOKEN: &str = "SILVERPLATE_PACKS_TOKEN";

    #[test]
    fn no_url_and_no_token_is_local_mode() {
        assert!(matches!(from_env(&env(&[])), Ok(Mode::Local)));
        assert!(matches!(
            from_env(&env(&[(URL, ""), (TOKEN, "")])),
            Ok(Mode::Local)
        ));
    }

    #[test]
    fn offline_needs_neither_url_nor_token() {
        let get = env(&[
            ("SILVERPLATE_PACKS_OFFLINE", "1"),
            ("SILVERPLATE_CACHE_DIR", "/tmp/c"),
        ]);
        match from_env(&get) {
            Ok(Mode::CopyOnly { cache_dir }) => assert_eq!(cache_dir, PathBuf::from("/tmp/c")),
            _ => panic!("expected copy-only mode"),
        }
    }

    #[test]
    fn offline_is_one_or_zero_and_any_other_value_is_an_error() {
        let base = [
            (URL, "http://h/acme/lists"),
            (TOKEN, "SECRET"),
            ("SILVERPLATE_CACHE_DIR", "/tmp/c"),
        ];
        let with = |value: &'static str| {
            let mut v = base.to_vec();
            v.push(("SILVERPLATE_PACKS_OFFLINE", value));
            from_env(&env(&v))
        };
        assert!(matches!(with("1"), Ok(Mode::CopyOnly { .. })));
        assert!(matches!(with("0"), Ok(Mode::Remote(_))));
        assert!(matches!(with(""), Ok(Mode::Remote(_))));
        for bad in ["true", "yes", "on", "2", " 1"] {
            let e = with(bad)
                .err()
                .unwrap_or_else(|| panic!("accepted {bad:?}"));
            assert!(e.contains("SILVERPLATE_PACKS_OFFLINE"), "{bad:?}: {e}");
            assert!(!e.contains("SECRET"), "{e}");
            assert!(!e.contains("acme"), "{e}");
        }
    }

    #[test]
    fn a_url_without_a_token_is_an_error_and_so_is_the_reverse() {
        let e = from_env(&env(&[(URL, "http://h/acme/lists")]))
            .err()
            .unwrap();
        assert!(e.contains("SILVERPLATE_PACKS_TOKEN"), "{e}");
        assert!(!e.contains("http://h/acme/lists"), "{e}");
        let e = from_env(&env(&[(TOKEN, "SECRET")])).err().unwrap();
        assert!(e.contains("SILVERPLATE_PACKS_URL"), "{e}");
        assert!(!e.contains("SECRET"), "{e}");
    }

    #[test]
    fn the_token_is_trimmed_and_may_not_hold_control_characters() {
        let c = remote(&[
            (URL, "http://h/acme/lists"),
            (TOKEN, "  SECRET\n"),
            ("HOME", "/h"),
        ]);
        assert_eq!(c.token.expose(), "SECRET");
        for bad in [
            "SEC\nRET",
            "SEC\rRET",
            "SEC\tRET",
            "SEC\u{7f}RET",
            "SEC\0RET",
        ] {
            let e = from_env(&env(&[(URL, "http://h/acme/lists"), (TOKEN, bad)]))
                .err()
                .unwrap();
            assert!(e.contains("SILVERPLATE_PACKS_TOKEN"), "{e}");
            assert!(!e.contains("SEC"), "{e}");
        }
    }

    #[test]
    fn a_url_with_a_query_fragment_or_userinfo_is_refused_without_echo() {
        for bad in [
            "http://h/acme/lists?private_token=LEAKY",
            "http://h/acme/lists#LEAKY",
            "http://LEAKY:pw@h/acme/lists",
            "http://LEAKY@h/acme/lists",
            "https://h/acme/lists/?x=LEAKY",
        ] {
            let e = from_env(&env(&[(URL, bad), (TOKEN, "SECRET")]))
                .err()
                .unwrap_or_else(|| panic!("accepted {bad}"));
            assert!(e.contains("SILVERPLATE_PACKS_URL"), "{e}");
            assert!(!e.contains("LEAKY"), "{e}");
        }
    }

    #[test]
    fn the_url_splits_into_base_and_project() {
        let c = remote(&[
            (URL, "http://10.0.0.1:8929/acme/lists.git/"),
            (TOKEN, "SECRET"),
            ("HOME", "/h"),
        ]);
        assert_eq!(c.base_url, "http://10.0.0.1:8929");
        assert_eq!(c.project_path, "acme/lists");
        assert_eq!(c.project_id(), "acme%2Flists");
        assert_eq!(c.curl, "curl");
    }

    #[test]
    fn only_http_and_https_urls_with_a_project_are_accepted() {
        for bad in ["ftp://h/a/b", "http://h", "http://h/a", "h/a/b"] {
            let e = from_env(&env(&[(URL, bad), (TOKEN, "SECRET")]))
                .err()
                .unwrap();
            assert!(e.contains("SILVERPLATE_PACKS_URL"), "{bad}: {e}");
            assert!(!e.contains("SECRET"), "{e}");
        }
        assert!(from_env(&env(&[
            (URL, "https://h/g/sub/p"),
            (TOKEN, "t"),
            ("HOME", "/h")
        ]))
        .is_ok());
    }

    #[test]
    fn the_token_never_prints() {
        let c = remote(&[
            (URL, "http://h/acme/lists"),
            (TOKEN, "SECRET"),
            ("HOME", "/h"),
        ]);
        assert!(!format!("{c:?}").contains("SECRET"));
        assert!(!format!("{}", c.token).contains("SECRET"));
        assert_eq!(c.token.expose(), "SECRET");
        let t = Token::new("SECRET".to_string());
        assert_eq!(t.scrub("a SECRET b SECRET"), "a **** b ****");
    }

    #[test]
    fn the_cache_dir_follows_the_order() {
        let with = |extra: &[(&str, &str)]| {
            let mut v = vec![(URL, "http://h/a/b"), (TOKEN, "t")];
            v.extend_from_slice(extra);
            remote(&v).cache_dir
        };
        let all = [
            ("SILVERPLATE_CACHE_DIR", "/one"),
            ("XDG_DATA_HOME", "/two"),
            ("LOCALAPPDATA", "/three"),
            ("HOME", "/four"),
        ];
        assert_eq!(with(&all), PathBuf::from("/one"));
        assert_eq!(with(&all[1..]), PathBuf::from("/two/silverplate"));
        assert_eq!(with(&all[2..]), PathBuf::from("/three/silverplate"));
        assert_eq!(
            with(&all[3..]),
            PathBuf::from("/four/.local/share/silverplate")
        );
    }

    #[test]
    fn format_date_is_utc() {
        assert_eq!(format_date(0), "1970-01-01");
        assert_eq!(format_date(1_699_999_999), "2023-11-14");
        assert_eq!(format_date(1_794_355_200), "2026-11-11");
    }
}
