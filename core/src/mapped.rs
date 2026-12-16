//! Text that remembers, for every byte, where it came from in the source document.

use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MappedText {
    text: String,
    /// Source range of each byte of `text`.
    map: Vec<(usize, usize)>,
    /// Source position just past the text.
    end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Piece {
    /// Copy these bytes (range in the text being edited), mappings included.
    Keep(Range<usize>),
    /// New text; every byte maps to the whole replaced range.
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Edit {
    pub(crate) range: Range<usize>,
    pub(crate) with: Vec<Piece>,
}

impl MappedText {
    /// Byte `i` of `text` maps to source `base+i .. base+i+1`.
    pub(crate) fn new(text: &str, base: usize) -> MappedText {
        MappedText {
            text: text.to_string(),
            map: (0..text.len()).map(|i| (base + i, base + i + 1)).collect(),
            end: base + text.len(),
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.text
    }

    /// Source position of byte `i`, or the stored end past the last byte.
    fn position(&self, i: usize) -> usize {
        self.map.get(i).map_or(self.end, |m| m.0)
    }

    /// The bytes `r` with their mappings; the end of the slice maps to where
    /// byte `r.end` came from (or to the stored end when `r.end` is the length).
    ///
    /// # Panics
    ///
    /// When `r.start > r.end`, when `r.end` is past the end of the text, or when
    /// either end is not on a `char` boundary. Callers pass ranges found in
    /// `as_str()`, so none of these should happen.
    pub(crate) fn slice(&self, r: Range<usize>) -> MappedText {
        MappedText {
            text: self.text[r.clone()].to_string(),
            map: self.map[r.clone()].to_vec(),
            end: self.position(r.end),
        }
    }

    fn copy_from(&mut self, from: &MappedText, r: Range<usize>) {
        self.text.push_str(&from.text[r.clone()]);
        self.map.extend_from_slice(&from.map[r]);
    }

    /// Apply sorted, non-overlapping edits whose ranges are in `self`.
    pub(crate) fn apply(&self, edits: &[Edit]) -> MappedText {
        let mut out = MappedText {
            text: String::with_capacity(self.text.len()),
            map: Vec::with_capacity(self.map.len()),
            end: self.end,
        };
        let mut at = 0;
        for edit in edits {
            out.copy_from(self, at..edit.range.start);
            let extent = if edit.range.is_empty() {
                let p = self.position(edit.range.start);
                (p, p)
            } else {
                (self.map[edit.range.start].0, self.map[edit.range.end - 1].1)
            };
            for piece in &edit.with {
                match piece {
                    Piece::Keep(r) => out.copy_from(self, r.clone()),
                    Piece::Text(t) => {
                        out.text.push_str(t);
                        out.map.resize(out.map.len() + t.len(), extent);
                    }
                }
            }
            at = edit.range.end;
        }
        out.copy_from(self, at..self.text.len());
        out
    }

    /// Source range covered by bytes `r`; an empty range collapses to a point.
    ///
    /// # Panics
    ///
    /// When `r` is not empty and `r.end` is past the end of the text. An empty
    /// range never panics: one past the end gives the stored end position.
    /// `char` boundaries are not checked (a range cutting a character is
    /// answered from the bytes it covers).
    pub(crate) fn source_span(&self, r: Range<usize>) -> Range<usize> {
        if r.is_empty() {
            let p = self.position(r.start);
            return p..p;
        }
        self.map[r.start].0..self.map[r.end - 1].1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_maps_bytes_to_source_positions() {
        let m = MappedText::new("a플", 10);
        assert_eq!(m.as_str(), "a플");
        assert_eq!(m.source_span(0..1), 10..11);
        assert_eq!(m.source_span(1..4), 11..14);
        assert_eq!(m.source_span(2..2), 12..12);
        assert_eq!(m.source_span(4..4), 14..14);
        assert_eq!(MappedText::new("", 7).source_span(0..0), 7..7);
    }
    #[test]
    fn slice_keeps_mapping() {
        let m = MappedText::new("abcdef", 5).slice(2..4);
        assert_eq!(m.as_str(), "cd");
        assert_eq!(m.source_span(0..2), 7..9);
        assert_eq!(m.source_span(2..2), 9..9);
        let tail = MappedText::new("abc", 0).slice(3..3);
        assert_eq!(tail.source_span(0..0), 3..3);
    }
    #[test]
    fn apply_replaces_and_keeps() {
        let m = MappedText::new("ab&amp;cd", 0);
        let e = m.apply(&[Edit {
            range: 2..7,
            with: vec![Piece::Text("&".into())],
        }]);
        assert_eq!(e.as_str(), "ab&cd");
        assert_eq!(e.source_span(2..3), 2..7);
        assert_eq!(e.source_span(3..5), 7..9);
        let k = m.apply(&[Edit {
            range: 0..4,
            with: vec![Piece::Keep(1..2)],
        }]);
        assert_eq!(k.as_str(), "bmp;cd");
        assert_eq!(k.source_span(0..1), 1..2);
        let gone = m.apply(&[Edit {
            range: 0..2,
            with: vec![],
        }]);
        assert_eq!(gone.as_str(), "&amp;cd");
        assert_eq!(gone.source_span(0..1), 2..3);
    }
}
