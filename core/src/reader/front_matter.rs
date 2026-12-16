//! YAML front matter at the top of a Markdown file. Its keys and one-word values (tags, slugs,
//! dates, codes) are data, not text a reader reads, so they are blanked; titles, descriptions and
//! list items that hold words are checked like any other line.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::mapped::{Edit, MappedText, Piece};

/// An optional list dash, then an optional `key:`.
static LEAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[ \t]*(?:-(?:[ \t]+|$))?(?:[A-Za-z_][A-Za-z0-9_-]*[ \t]*:(?:[ \t]+|$))?").unwrap()
});
/// One token with no space and nothing but ASCII letters, digits and `_.:/+-`.
static ONE_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_.:/+-]*$").unwrap());

/// The index in `lines` of the line that closes front matter opened by `---` on the first line.
/// Without a closing `---` or `...` there is no front matter: the first line is a thematic break.
pub(super) fn closing_line(text: &str, lines: &[Range<usize>]) -> Option<usize> {
    let first = lines.first()?;
    if text[first.clone()].trim_start_matches('\u{feff}').trim_end() != "---" {
        return None;
    }
    lines
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, r)| matches!(text[(*r).clone()].trim_end(), "---" | "..."))
        .map(|(i, _)| i)
}

/// A front-matter line with its key and one-word values blanked, or `None` for a YAML comment.
pub(super) fn data_blanked(line: &str, base: usize) -> Option<MappedText> {
    if line.trim_start().starts_with('#') {
        return None;
    }
    let mut edits = Vec::new();
    let lead = LEAD.find(line).map_or(0, |m| m.end());
    if lead > 0 {
        edits.push(blank(0..lead));
    }
    let value = trimmed(line, lead..line.len());
    let text = &line[value.clone()];
    if text.len() >= 2 && text.starts_with('[') && text.ends_with(']') {
        let mut at = value.start + 1;
        for item in line[at..value.end - 1].split(',') {
            let r = trimmed(line, at..at + item.len());
            if one_word(&line[r.clone()]) {
                edits.push(blank(r));
            }
            at += item.len() + 1;
        }
    } else if one_word(text) {
        edits.push(blank(value));
    }
    Some(MappedText::new(line, base).apply(&edits))
}

fn blank(range: Range<usize>) -> Edit {
    Edit {
        range,
        with: vec![Piece::Text(" ".to_string())],
    }
}

/// `r` without the spaces and tabs at either end.
fn trimmed(line: &str, r: Range<usize>) -> Range<usize> {
    let s = &line[r.clone()];
    let start = r.start + (s.len() - s.trim_start_matches([' ', '\t']).len());
    let end = r.end - (s.len() - s.trim_end_matches([' ', '\t', '\r', '\n']).len());
    start..end.max(start)
}

fn one_word(value: &str) -> bool {
    let unquoted = ['\'', '"']
        .iter()
        .find_map(|q| value.strip_prefix(*q).and_then(|v| v.strip_suffix(*q)))
        .unwrap_or(value);
    ONE_WORD.is_match(unquoted)
}
