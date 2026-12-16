//! Org and Markdown, line by line. A port of Python's `_lines`.

use std::sync::LazyLock;

use regex::Regex;

use super::front_matter;
use super::skip::{marker, Marker};
use super::{Read, Reader, UnclosedOff, Unit, UnitKind};
use crate::finding::{CheckError, Format, Where};
use crate::mapped::MappedText;
use crate::prose::to_prose;
use crate::py::{casefold, splitlines, strip, SPACE, WORD};

/// Headings that are, whole, a reference section; compared case-folded without a trailing colon.
const EXEMPT_WHOLE: [&str; 4] = ["출처", "참고 자료", "sources", "bibliography"];

/// Headings whose section is for technical readers, compared case-folded.
const EXEMPT: [&str; 7] = [
    "기술 담당자용",
    "부록",
    "참고 문헌",
    "참고문헌",
    "대조 기준",
    "appendix",
    "references",
];

static ORG_BEGIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"(?i)^#\+begin_[{WORD}]+")).unwrap());
static ORG_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^#\+end_").unwrap());
static FENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(```|~~~)").unwrap());
static DRAWER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^:[A-Za-z_]+:").unwrap());
static ORG_HEADING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^(\*+)[{SPACE}]")).unwrap());
static MD_HEADING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^(#{{1,6}})[{SPACE}]")).unwrap());

#[derive(PartialEq)]
enum Block {
    Org,
    Fence,
}

pub(crate) struct LinesReader {
    pub(crate) format: Format,
}

impl Reader for LinesReader {
    fn read(&self, text: &str) -> Result<Read, CheckError> {
        let org = self.format == Format::Org;
        let heading_re = if org { &ORG_HEADING } else { &MD_HEADING };
        let mut block: Option<Block> = None;
        let mut exempt_level: Option<usize> = None;
        let mut units = Vec::new();
        let mut off: Option<UnclosedOff> = None;
        let lines = splitlines(text);
        let front = if org { None } else { front_matter::closing_line(text, &lines) };
        for (i, r) in lines.into_iter().enumerate() {
            let line = &text[r.clone()];
            if let Some(end) = front.filter(|end| i <= *end) {
                if i > 0 && i < end {
                    if let Some(raw) = front_matter::data_blanked(line, r.start) {
                        let prose = to_prose(&raw);
                        units.push(Unit {
                            location: Where::Line(i + 1),
                            kind: UnitKind::Prose,
                            raw,
                            prose,
                            located: true,
                        });
                    }
                }
                continue;
            }
            let stripped = strip(line);
            if org && block.is_none() && ORG_BEGIN.is_match(stripped) {
                block = Some(Block::Org);
                continue;
            }
            if block == Some(Block::Org) {
                if ORG_END.is_match(stripped) {
                    block = None;
                }
                continue;
            }
            if FENCE.is_match(stripped) {
                block = if block.is_some() {
                    None
                } else {
                    Some(Block::Fence)
                };
                continue;
            }
            if block == Some(Block::Fence) {
                continue;
            }
            match marker(line, self.format) {
                Some(Marker::Off) => {
                    if off.is_none() {
                        off = Some(UnclosedOff { line: i + 1, span: r.clone() });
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
            if stripped.starts_with("#+") || DRAWER.is_match(stripped) {
                continue;
            }
            if org && (stripped == "#" || stripped.starts_with("# ")) {
                continue;
            }
            let heading = heading_re.captures(line).map(|c| c[1].len());
            if let Some(level) = heading {
                if exempt_level.is_some_and(|e| level <= e) {
                    exempt_level = None;
                }
                if exempt_level.is_none() {
                    let folded = casefold(stripped);
                    let title = folded.trim_start_matches(if org { '*' } else { '#' }).trim();
                    let title = title.strip_suffix([':', '：']).unwrap_or(title).trim();
                    if EXEMPT.iter().any(|m| folded.contains(m)) || EXEMPT_WHOLE.contains(&title) {
                        exempt_level = Some(level);
                    }
                }
            }
            if exempt_level.is_some() {
                continue;
            }
            let raw = MappedText::new(line, r.start);
            let prose = to_prose(&raw);
            let label = heading.is_some() || stripped.starts_with('|');
            units.push(Unit {
                location: Where::Line(i + 1),
                kind: if label {
                    UnitKind::Label
                } else {
                    UnitKind::Prose
                },
                raw,
                prose,
                located: true,
            });
        }
        Ok(Read { units, unclosed_off: off })
    }
}

#[cfg(test)]
mod tests {
    use crate::{check, Format, TermList};

    fn run(text: &str, format: Format) -> Vec<String> {
        let terms = TermList::from_csv("test", "term,regex,gloss,action\nBH-FDR,,다중 검정 보정,explain\n플릿,플릿|함대,전장비,replace\n").unwrap();
        check(text, format, &terms)
            .unwrap()
            .iter()
            .map(|f| format!("{} {} {}", f.location, f.kind.as_str(), f.term))
            .collect()
    }
    fn org(text: &str) -> Vec<String> {
        run(text, Format::Org)
    }

    #[test]
    fn a_form_feed_is_a_line_break() {
        assert_eq!(org("a\x0c플릿"), ["2 replace 플릿"]);
    }
    #[test]
    fn a_heading_must_start_at_column_zero() {
        assert_eq!(org(" * BH-FDR"), ["1 unexplained BH-FDR"]);
    }
    #[test]
    fn drawer_lines_are_skipped() {
        assert_eq!(org(":PROPERTIES:\n:ID: 플릿\n:END:"), Vec::<String>::new());
    }
    #[test]
    fn begin_without_a_name_opens_no_block() {
        assert_eq!(org("#+begin_\n플릿"), ["2 replace 플릿"]);
    }
    #[test]
    fn seven_hashes_are_not_a_heading() {
        assert_eq!(
            run("####### 플릿 BH-FDR", Format::Markdown),
            ["1 unexplained BH-FDR", "1 replace 플릿"]
        );
    }
    #[test]
    fn tilde_fences_hide_their_content() {
        assert_eq!(
            run("~~~\n플릿\n~~~\nBH-FDR", Format::Markdown),
            ["4 unexplained BH-FDR"]
        );
    }
    #[test]
    fn uppercase_org_blocks_open_and_close() {
        assert_eq!(
            org("#+BEGIN_SRC sql\n플릿\n#+END_SRC\nBH-FDR"),
            ["4 unexplained BH-FDR"]
        );
    }
    #[test]
    fn an_unterminated_block_hides_the_rest_of_the_document() {
        assert_eq!(org("#+begin_src\n플릿\n\nBH-FDR"), Vec::<String>::new());
        assert_eq!(
            run("```\n플릿\n\nBH-FDR", Format::Markdown),
            Vec::<String>::new()
        );
        assert_eq!(
            run("~~~\n플릿\n\nBH-FDR", Format::Markdown),
            Vec::<String>::new()
        );
    }
    #[test]
    fn a_backtick_fence_inside_an_org_block_is_just_block_content() {
        assert_eq!(
            org("#+begin_src\n```\n플릿\n#+end_src\nBH-FDR"),
            ["5 unexplained BH-FDR"]
        );
    }
    #[test]
    fn an_org_begin_inside_a_fence_is_just_fence_content() {
        assert_eq!(org("```\n#+begin_src\n```\n플릿"), ["4 replace 플릿"]);
    }
    #[test]
    fn a_higher_level_heading_ends_an_exempt_section() {
        assert_eq!(
            org("** 부록\nBH-FDR 플릿\n* 상위\nBH-FDR 플릿"),
            ["4 unexplained BH-FDR", "4 replace 플릿"]
        );
        assert_eq!(
            run("## 부록\n플릿\n# 상위\n플릿", Format::Markdown),
            ["4 replace 플릿"]
        );
    }
    #[test]
    fn exempt_markers_are_case_folded() {
        assert_eq!(org("* APPENDIX\nBH-FDR"), Vec::<String>::new());
    }
    #[test]
    fn text_between_skip_markers_is_not_checked() {
        let md = "플릿\n<!-- silverplate: off -->\n플릿\n<!-- silverplate: on -->\n플릿\n";
        assert_eq!(run(md, Format::Markdown), ["1 replace 플릿", "5 replace 플릿"]);
        assert_eq!(run(md, Format::Text), ["1 replace 플릿", "5 replace 플릿"]);
        let org = "플릿\n# silverplate: off\n플릿\n# silverplate: on\n플릿\n";
        assert_eq!(run(org, Format::Org), ["1 replace 플릿", "5 replace 플릿"]);
    }
    #[test]
    fn a_marker_inside_a_fence_is_code() {
        assert_eq!(run("```\n<!-- silverplate: off -->\n```\n플릿\n", Format::Markdown), ["4 replace 플릿"]);
    }
    fn with_validation(text: &str, format: Format) -> Vec<String> {
        let terms = TermList::from_csv("test", "term,regex,gloss,action\nValidation,,검증,replace\n플릿,플릿|함대,전장비,replace\n").unwrap();
        check(text, format, &terms)
            .unwrap()
            .iter()
            .map(|f| format!("{} {} {}", f.location, f.kind.as_str(), f.term))
            .collect()
    }
    #[test]
    fn front_matter_keys_and_one_word_values_are_not_checked() {
        let doc = "---\ntitle: '플릿 점검'\ntags: [warpage, verification-validation]\narea: validation\nvalidation: 함대\nupdated: 2026-11-29\n---\n본문\n";
        assert_eq!(with_validation(doc, Format::Markdown), ["2 replace 플릿", "5 replace 플릿"]);
        assert_eq!(with_validation(doc, Format::Text), ["2 replace 플릿", "5 replace 플릿"]);
        let terms = TermList::from_csv("test", "term,regex,gloss,action\n플릿,,전장비,replace\n").unwrap();
        let f = check(doc, Format::Markdown, &terms).unwrap();
        let at = doc.find("플릿").unwrap();
        assert_eq!(f[0].span, Some(at..at + "플릿".len()));
    }
    #[test]
    fn front_matter_sentences_are_checked_whole() {
        let doc = "---\nquestions:\n  - 플릿 현황은 어떻습니까?\n  - validation\n  - validation 결과입니까?\ndescription: >\n  validation 설명\n---\n";
        assert_eq!(
            with_validation(doc, Format::Markdown),
            ["3 replace 플릿", "5 replace Validation", "7 replace Validation"]
        );
    }
    #[test]
    fn a_comment_in_front_matter_is_not_a_heading() {
        assert_eq!(with_validation("---\n# 부록\ntitle: x\n---\n플릿\n", Format::Markdown), ["5 replace 플릿"]);
    }
    #[test]
    fn front_matter_closes_with_three_dots_too() {
        assert_eq!(with_validation("---\ntags: [validation]\n...\n플릿\n", Format::Markdown), ["4 replace 플릿"]);
    }
    #[test]
    fn dashes_that_are_not_front_matter_leave_the_text_checked() {
        // Never closed: a thematic break, not front matter.
        assert_eq!(with_validation("---\ntags: [validation]\n", Format::Markdown), ["2 replace Validation"]);
        // Not on the first line.
        assert_eq!(
            with_validation("본문\n---\ntags: [validation]\n---\n", Format::Markdown),
            ["3 replace Validation"]
        );
        // Org has keyword lines instead.
        assert_eq!(with_validation("---\ntags: [validation]\n---\n", Format::Org), ["2 replace Validation"]);
    }
    #[test]
    fn whole_heading_reference_sections_are_skipped() {
        for h in ["## 출처", "## Sources", "## 참고 자료:", "## BIBLIOGRAPHY"] {
            let doc = format!("{h}\n- [1] 플릿\n## 다음\n플릿\n");
            assert_eq!(run(&doc, Format::Markdown), ["4 replace 플릿"], "{h}");
        }
        for h in ["## 오차의 출처", "## Data sources"] {
            assert_eq!(run(&format!("{h}\n플릿\n"), Format::Markdown), ["2 replace 플릿"], "{h}");
        }
        assert_eq!(run("* 출처\n플릿\n* 다음\n플릿\n", Format::Org), ["4 replace 플릿"]);
    }
}
