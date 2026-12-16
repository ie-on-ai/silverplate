//! Readers cut a document into units; rules look at each unit.

mod entities;
mod front_matter;
mod html;
mod json;
mod lines;
pub(crate) mod skip;

use crate::finding::{CheckError, Format, Where};
use crate::mapped::MappedText;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnitKind {
    Prose,
    Label,
}

pub(crate) struct Unit {
    pub(crate) location: Where,
    pub(crate) kind: UnitKind,
    pub(crate) raw: MappedText,
    pub(crate) prose: MappedText,
    /// Whether `prose` maps to real positions in the given text.
    pub(crate) located: bool,
}

/// An `off` marker that was never closed: the rest of the document was skipped.
pub(crate) struct UnclosedOff {
    pub(crate) line: usize,
    /// The `off` line's bytes in the text.
    pub(crate) span: std::ops::Range<usize>,
}

pub(crate) struct Read {
    pub(crate) units: Vec<Unit>,
    pub(crate) unclosed_off: Option<UnclosedOff>,
}

pub(crate) trait Reader {
    fn read(&self, text: &str) -> Result<Read, CheckError>;
}

pub(crate) fn reader_for(format: Format) -> Box<dyn Reader> {
    match format {
        Format::Org | Format::Markdown | Format::Text => Box::new(lines::LinesReader { format }),
        Format::Html => Box::new(html::HtmlReader),
        Format::Json => Box::new(json::JsonReader),
    }
}
