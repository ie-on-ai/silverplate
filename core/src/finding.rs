//! What the checker reports.

use std::fmt;
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Where {
    Line(usize),
    Pointer(String),
}

impl fmt::Display for Where {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Where::Line(n) => write!(f, "{n}"),
            Where::Pointer(p) => f.write_str(p),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Replace,
    Unexplained,
    MarkdownLeak,
    Markup,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Replace => "replace",
            Kind::Unexplained => "unexplained",
            Kind::MarkdownLeak => "markdown-leak",
            Kind::Markup => "markup",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Warning,
    Information,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// `"jargon"` or `"markdown-leak"`.
    pub rule: &'static str,
    pub kind: Kind,
    pub term: String,
    pub gloss: String,
    pub source: String,
    pub severity: Severity,
    pub location: Where,
    /// Bytes in the text given to `check`.
    pub span: Option<Range<usize>>,
    /// Another occurrence of the same list row in the same unit.
    pub repeat: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Org,
    Markdown,
    Text,
    Html,
    Json,
}

impl Format {
    /// `suffix` includes its dot, e.g. `".org"`; case does not matter.
    pub fn from_suffix(suffix: &str) -> Format {
        match suffix.to_lowercase().as_str() {
            ".org" => Format::Org,
            ".html" | ".htm" => Format::Html,
            ".json" => Format::Json,
            ".txt" => Format::Text,
            _ => Format::Markdown,
        }
    }

    pub fn from_name(name: &str) -> Option<Format> {
        match name {
            "org" => Some(Format::Org),
            "md" => Some(Format::Markdown),
            "txt" => Some(Format::Text),
            "html" => Some(Format::Html),
            "json" => Some(Format::Json),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckError(pub String);

impl fmt::Display for CheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CheckError {}

/// The findings the command line prints: one per line of the document.
pub fn cli_view(findings: &[Finding]) -> impl Iterator<Item = &Finding> {
    findings.iter().filter(|f| !f.repeat)
}
