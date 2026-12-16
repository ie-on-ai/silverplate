//! Credential-free repository identity. Metadata is provenance, not authentication.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use super::config::RemoteConfig;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SourceIdentity(String);

impl SourceIdentity {
    pub fn from_config(c: &RemoteConfig) -> Result<Self, String> {
        Self::parse(&format!("{}/{}", c.base_url, c.project_path))
    }

    fn parse(raw: &str) -> Result<Self, String> {
        let bad = || "invalid packs source identity".to_string();
        let u = url::Url::parse(raw).map_err(|_| bad())?;
        if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none()
            || !u.username().is_empty() || u.password().is_some()
            || u.query().is_some() || u.fragment().is_some() {
            return Err(bad());
        }
        let path = u.path().trim_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        if path.split('/').count() < 2 || path.split('/').any(str::is_empty) {
            return Err(bad());
        }
        Ok(Self(format!("{}/{}", u.origin().ascii_serialization(), path)))
    }

    pub fn namespace(&self) -> String {
        format!("{:x}", Sha256::digest(self.0.as_bytes()))
    }

    pub fn as_str(&self) -> &str { &self.0 }
}

impl TryFrom<String> for SourceIdentity {
    type Error = String;
    fn try_from(raw: String) -> Result<Self, String> {
        let identity = Self::parse(&raw)?;
        if identity.0 != raw { return Err("noncanonical packs source identity".into()); }
        Ok(identity)
    }
}
impl From<SourceIdentity> for String {
    fn from(s: SourceIdentity) -> Self { s.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn equivalent_urls_share_a_namespace_but_distinct_sources_do_not() {
        let a = SourceIdentity::parse("https://EXAMPLE.com:443/group/Lists.git/").unwrap();
        assert_eq!(a.as_str(), "https://example.com/group/Lists");
        assert_eq!(a, SourceIdentity::parse("https://example.com/group/Lists").unwrap());
        for other in ["http://example.com/group/Lists", "https://example.com/group/lists",
                      "https://example.com/other/Lists"] {
            assert_ne!(a.namespace(), SourceIdentity::parse(other).unwrap().namespace());
        }
    }
    #[test]
    fn identity_metadata_rejects_credentials_and_noncanonical_values() {
        for bad in ["https://secret@example.com/g/p", "file:///g/p",
                    "https://example.com/g/p?secret", "https://EXAMPLE.com/g/p"] {
            assert!(SourceIdentity::try_from(bad.to_string()).is_err());
        }
    }
}
