//! HTML, line by line. A port of Python's `_html_lines` and `html.unescape`.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use super::entities::{HTML5, INVALID_CHARREFS, INVALID_CODEPOINTS};
use super::skip::{marker, Marker};
use super::{Read, Reader, UnclosedOff, Unit, UnitKind};
use crate::finding::{CheckError, Format, Where};
use crate::mapped::{Edit, MappedText, Piece};
use crate::prose::to_prose;
use crate::py::WORD;

static CODE_LIKE: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
    unlimited(&format!(
        r"(?is)<(script|style|pre|code)(?![{WORD}]).*?</\1>"
    ))
});
static LABEL_BLOCK: LazyLock<fancy_regex::Regex> =
    LazyLock::new(|| unlimited(&format!(r"(?is)<(h[1-6]|table)(?![{WORD}]).*?</\1>")));
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static CHARREF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"&(#[0-9]+;?|#[xX][0-9a-fA-F]+;?|[^\t\n\x0c <&#;]{1,32};?)").unwrap()
});

/// Python's `re` has no backtrack limit; neither do these patterns.
fn unlimited(pattern: &str) -> fancy_regex::Regex {
    fancy_regex::RegexBuilder::new(pattern)
        .backtrack_limit(usize::MAX)
        .build()
        .unwrap()
}

/// Spans of every match; a fancy-regex runtime error ends the search.
fn spans(re: &fancy_regex::Regex, text: &str) -> Vec<Range<usize>> {
    re.find_iter(text)
        .map_while(Result::ok)
        .map(|m| m.range())
        .collect()
}

fn named(name: &str) -> Option<&'static str> {
    HTML5
        .binary_search_by(|(n, _)| (*n).cmp(name))
        .ok()
        .map(|i| HTML5[i].1)
}

/// The edit for one charref match at `at` (`s` is the text after `&`), or
/// `None` when Python returns the match unchanged.
fn replacement(s: &str, at: usize) -> Option<Vec<Piece>> {
    if let Some(num) = s.strip_prefix('#') {
        let digits = num.trim_end_matches(';');
        let (digits, radix) = match digits.strip_prefix(['x', 'X']) {
            Some(hex) => (hex, 16),
            None => (digits, 10),
        };
        let n = digits.chars().fold(0u32, |acc, c| {
            acc.saturating_mul(radix)
                .saturating_add(c.to_digit(radix).unwrap_or(0))
        });
        if let Ok(i) = INVALID_CHARREFS.binary_search_by(|(k, _)| k.cmp(&n)) {
            return Some(vec![Piece::Text(INVALID_CHARREFS[i].1.to_string())]);
        }
        if (0xD800..=0xDFFF).contains(&n) || n > 0x10FFFF {
            return Some(vec![Piece::Text("\u{fffd}".to_string())]);
        }
        if INVALID_CODEPOINTS.binary_search(&n).is_ok() {
            return Some(vec![]);
        }
        let c = char::from_u32(n).expect("surrogates and out-of-range values handled above");
        return Some(vec![Piece::Text(c.to_string())]);
    }
    if let Some(v) = named(s) {
        return Some(vec![Piece::Text(v.to_string())]);
    }
    let ends: Vec<usize> = s.char_indices().map(|(i, _)| i).collect();
    // Python: `for x in range(len(s)-1, 1, -1): s[:x]`, counted in characters.
    for x in (2..ends.len()).rev() {
        if let Some(v) = named(&s[..ends[x]]) {
            let start = at + 1 + ends[x];
            return Some(vec![
                Piece::Text(v.to_string()),
                Piece::Keep(start..at + 1 + s.len()),
            ]);
        }
    }
    None
}

/// Python's `html.unescape` as edits on `text`.
pub(crate) fn unescape_edits(text: &str) -> Vec<Edit> {
    CHARREF
        .captures_iter(text)
        .filter_map(|c| {
            let whole = c.get(0).unwrap();
            replacement(&c[1], whole.start()).map(|with| Edit {
                range: whole.range(),
                with,
            })
        })
        .collect()
}

pub(crate) struct HtmlReader;

impl Reader for HtmlReader {
    fn read(&self, text: &str) -> Result<Read, CheckError> {
        let source = MappedText::new(text, 0);
        let blank: Vec<Edit> = spans(&CODE_LIKE, text)
            .into_iter()
            .map(|range| Edit {
                with: vec![Piece::Text(
                    "\n".repeat(text[range.clone()].matches('\n').count()),
                )],
                range,
            })
            .collect();
        let blanked = source.apply(&blank);
        let labels = spans(&LABEL_BLOCK, blanked.as_str());
        let mut units = Vec::new();
        let mut off: Option<UnclosedOff> = None;
        let mut offset = 0;
        for (i, line) in blanked.as_str().split('\n').enumerate() {
            let (start, next) = (offset, offset + line.len() + 1);
            offset = next;
            match marker(line, Format::Html) {
                Some(Marker::Off) => {
                    if off.is_none() {
                        let end = start + line.trim_end_matches('\r').len();
                        off = Some(UnclosedOff { line: i + 1, span: blanked.source_span(start..end) });
                    }
                    continue;
                }
                Some(Marker::On) => {
                    off = None;
                    continue;
                }
                None => {}
            }
            if off.is_some() {
                continue;
            }
            let label = labels.iter().any(|r| {
                (r.start <= start && start < r.end) || (start <= r.start && r.start < next)
            });
            let raw = blanked.slice(start..start + line.len());
            let tags: Vec<Edit> = TAG
                .find_iter(raw.as_str())
                .map(|m| Edit {
                    range: m.range(),
                    with: vec![Piece::Text(" ".to_string())],
                })
                .collect();
            let plain = raw.apply(&tags);
            let plain = plain.apply(&unescape_edits(plain.as_str()));
            units.push(Unit {
                location: Where::Line(i + 1),
                kind: if label {
                    UnitKind::Label
                } else {
                    UnitKind::Prose
                },
                prose: to_prose(&plain),
                raw,
                located: true,
            });
        }
        Ok(Read { units, unclosed_off: off })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, cli_view, Format, TermList};

    fn unescaped(s: &str) -> String {
        MappedText::new(s, 0)
            .apply(&unescape_edits(s))
            .as_str()
            .to_string()
    }
    fn replace_list() -> TermList {
        TermList::from_csv(
            "test",
            "term,regex,gloss,action\n플릿,플릿|함대,전장비,replace\n",
        )
        .unwrap()
    }

    #[test]
    fn a_block_over_a_million_characters_is_still_blanked() {
        let text = format!(
            "<script>var api=1;{}플릿</script>\n<p>플릿</p>",
            "x".repeat(1_100_000)
        );
        let found = check(&text, Format::Html, &replace_list()).unwrap();
        let got: Vec<String> = found
            .iter()
            .map(|f| format!("{} {}", f.location, f.term))
            .collect();
        assert_eq!(got, ["2 플릿"]);
    }
    #[test]
    fn unescape_matches_python() {
        for (input, want) in [
            ("&amp; &lt;b&gt;", "& <b>"),
            ("&nbsp;x", "\u{a0}x"),
            ("&copy 2026", "© 2026"),
            ("&ampx", "&x"),
            ("&#0;", "\u{fffd}"),
            ("&#x80;", "€"),
            ("&unknown;", "&unknown;"),
            ("&#xD800;", "\u{fffd}"),
            ("&#1114112;", "\u{fffd}"),
            ("&notit;", "¬it;"),
            ("&AMP;", "&"),
        ] {
            assert_eq!(unescaped(input), want, "{input}");
        }
    }
    #[test]
    fn block_removal_ignores_case_and_keeps_line_numbers() {
        let found = check(
            "<PRE>\n플릿\n</pre>\n<p>플릿</p>",
            Format::Html,
            &replace_list(),
        )
        .unwrap();
        let got: Vec<String> = found
            .iter()
            .map(|f| format!("{} {} {}", f.location, f.kind.as_str(), f.term))
            .collect();
        assert_eq!(got, ["4 replace 플릿"]);
    }
    #[test]
    fn an_entity_before_a_term_keeps_the_span_on_the_term() {
        let text = "a<b>&amp;</b>플릿 &lt;플릿";
        let found = check(text, Format::Html, &replace_list()).unwrap();
        assert_eq!(found.len(), 2);
        for f in &found {
            assert_eq!(f.kind.as_str(), "replace");
            assert_eq!(&text[f.span.clone().unwrap()], "플릿");
        }
        let shown: Vec<String> = cli_view(&found)
            .map(|f| format!("{} {} {}", f.location, f.kind.as_str(), f.term))
            .collect();
        assert_eq!(shown, ["1 replace 플릿"]);
    }
}
