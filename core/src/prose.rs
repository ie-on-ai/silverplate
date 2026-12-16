//! Running-text cleanup: links reduced to descriptions, URLs and inline code removed.

use crate::mapped::{Edit, MappedText, Piece};
use crate::py::{SPACE, WORD};
use regex::Regex;
use std::sync::LazyLock;

static ORG_LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[\[([^\]]+)\](?:\[([^\]]+)\])?\]").unwrap());
static MD_LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]*)\]\([^)]*\)").unwrap());
static URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"https?://[^{SPACE}]+")).unwrap());
static INLINE: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
    fancy_regex::RegexBuilder::new(&format!(
        r"(?:`[^`]*`|(?<![{WORD}=~])[=~][^{SPACE}=~][^=~\n]*?[=~](?![{WORD}=~]))"
    ))
    .backtrack_limit(usize::MAX)
    .build()
    .unwrap()
});
static EXPLAINED_AFTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^[{SPACE}]*[(（][{SPACE}]*[^)）{SPACE}][^)）]*[)）]"
    ))
    .unwrap()
});

fn keep_group(m: Option<regex::Match<'_>>) -> Vec<Piece> {
    m.map(|g| vec![Piece::Keep(g.range())]).unwrap_or_default()
}

/// Python `_prose`: four substitutions, left to right, in order.
pub(crate) fn to_prose(line: &MappedText) -> MappedText {
    let edits: Vec<Edit> = ORG_LINK
        .captures_iter(line.as_str())
        .map(|c| Edit {
            range: c.get(0).unwrap().range(),
            with: keep_group(c.get(2)),
        })
        .collect();
    let line = line.apply(&edits);
    let edits: Vec<Edit> = MD_LINK
        .captures_iter(line.as_str())
        .map(|c| Edit {
            range: c.get(0).unwrap().range(),
            with: keep_group(c.get(1)),
        })
        .collect();
    let line = line.apply(&edits);
    let edits: Vec<Edit> = URL
        .find_iter(line.as_str())
        .map(|m| Edit {
            range: m.range(),
            with: vec![Piece::Text(" ".to_string())],
        })
        .collect();
    let line = line.apply(&edits);
    let edits: Vec<Edit> = INLINE
        .find_iter(line.as_str())
        .map_while(Result::ok)
        .map(|m| Edit {
            range: m.range(),
            with: vec![Piece::Text(" ".to_string())],
        })
        .collect();
    line.apply(&edits)
}

/// Python `_explained`, on byte offsets into `text`.
pub(crate) fn explained(text: &str, start: usize, end: usize) -> bool {
    if EXPLAINED_AFTER.is_match(&text[end..]) {
        return true;
    }
    let before = &text[..start];
    let Some(opening) = before.rfind(['(', '（']) else {
        return false;
    };
    if before[opening..].contains([')', '）']) {
        return false;
    }
    text[end..].contains([')', '）'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_huge_line_of_inline_code_lookalikes_does_not_panic() {
        let line = format!("{}플릿", "=a ".repeat(400_000));
        assert!(prose(&line).contains("플릿"));
    }

    fn prose(s: &str) -> String {
        to_prose(&MappedText::new(s, 0)).as_str().to_string()
    }
    #[test]
    fn prose_matches_python() {
        assert_eq!(prose("[[https://example.com][플릿]] 현황"), "플릿 현황");
        assert_eq!(prose("[문서](https://example.com/api) 참고"), "문서 참고");
        assert_eq!(prose("see https://example.com/api now"), "see   now");
        assert_eq!(
            prose("값은 =커밋= 과 ~api~ 와 `BH-FDR` 이다"),
            "값은   과   와   이다"
        );
        assert_eq!(prose("a=b=c 와 x =y= z"), "a=b=c 와 x   z");
        assert_eq!(prose("=a b=c"), "=a b=c");
        assert_eq!(prose("[[a][b]] [[c]] [[d][]]"), "b  [[d][]]");
    }
    #[test]
    fn spans_survive_link_and_inline_removal() {
        let line = "[[https://example.com][플릿]] 현황";
        let p = to_prose(&MappedText::new(line, 100));
        assert_eq!(p.source_span(0..6), 123..129);
        let line = "`x` 플릿";
        let p = to_prose(&MappedText::new(line, 0));
        let at = p.as_str().find("플릿").unwrap();
        assert_eq!(&line[p.source_span(at..at + 6)], "플릿");
    }
    #[test]
    fn a_term_after_several_edits_on_one_line_keeps_its_exact_span() {
        let line = "[[https://x.y][a]] 플릿 https://u.com `c` 플릿 [d](http://e.f) =z= 플릿";
        let base = 50;
        let p = to_prose(&MappedText::new(line, base));
        let want: Vec<_> = line
            .match_indices("플릿")
            .map(|(i, t)| base + i..base + i + t.len())
            .collect();
        let got: Vec<_> = p
            .as_str()
            .match_indices("플릿")
            .map(|(i, t)| p.source_span(i..i + t.len()))
            .collect();
        assert_eq!(want.len(), 3);
        assert_eq!(got, want);
    }
    #[test]
    fn a_url_ends_at_the_separator_controls_like_pythons_whitespace() {
        assert_eq!(prose("see https://a.com/x\x1c플릿"), "see  \x1c플릿");
        assert_eq!(prose("see https://a.com/x\x1f플릿"), "see  \x1f플릿");
        let line = "https://a.com/x\x1c플릿";
        let p = to_prose(&MappedText::new(line, 0));
        let at = p.as_str().find("플릿").unwrap();
        assert_eq!(p.source_span(at..at + 6), 16..22);
    }
    #[test]
    fn explained_matches_python() {
        for (text, want) in [
            ("BH-FDR(다중 검정 보정)으로", true),
            ("다중 검정 보정(BH-FDR)으로", true),
            ("(a) BH-FDR 이후 (b)", false),
            ("(설명 BH-FDR", false),
            ("BH-FDR ( ) 뒤", false),
            ("BH-FDR （검정） 뒤", true),
            ("( x ) BH-FDR )", false),
        ] {
            let s = text.find("BH-FDR").unwrap();
            assert_eq!(explained(text, s, s + 6), want, "{text}");
        }
    }
}
