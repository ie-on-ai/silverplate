//! Cases ported from the Python tests, through the public API only.

use silverplate_core::{check, cli_view, Action, Format, TermList};

const NONE: [&str; 0] = [];
fn terms() -> TermList {
    TermList::from_csv("test", "term,regex,gloss,action\nBH-FDR,,다중 검정 보정,explain\n플릿,플릿|함대,전장비,replace\n커밋,,,explain\napi,,,explain\n").unwrap()
}
fn lint_as(text: &str, format: Format, terms: &TermList) -> Vec<String> {
    let found = check(text, format, terms).unwrap();
    cli_view(&found)
        .map(|f| format!("{} {} {}", f.location, f.kind.as_str(), f.term))
        .collect()
}
fn lint(text: &str) -> Vec<String> {
    lint_as(text, Format::Org, &terms())
}
fn lint_md(text: &str) -> Vec<String> {
    lint_as(text, Format::Markdown, &terms())
}

#[test]
fn the_first_unexplained_use_is_flagged_once() {
    assert_eq!(
        lint("BH-FDR 로 보정했다.\n다시 BH-FDR 을 썼다."),
        ["1 unexplained BH-FDR"]
    );
}
#[test]
fn a_first_use_with_its_explanation_passes_and_covers_later_uses() {
    for first in [
        "BH-FDR(다중 검정 보정)으로 보정",
        "다중 검정 보정(BH-FDR)으로",
        "보정했다 (전문 명칭 BH-FDR).",
        "보정했다（BH-FDR）.",
    ] {
        assert_eq!(
            lint(&format!("{first}\n나중에 BH-FDR 만 쓴다.")),
            NONE,
            "{first}"
        );
    }
}
#[test]
fn replace_words_are_flagged_at_every_use_even_with_an_explanation() {
    assert_eq!(
        lint("플릿 전체에서\n함대 기준으로\n전장비(플릿)"),
        ["1 replace 플릿", "2 replace 플릿", "3 replace 플릿"]
    );
}
#[test]
fn korean_terms_never_start_inside_a_longer_word_but_take_particles() {
    assert_eq!(lint("MR 템플릿을 고른다"), NONE);
    assert_eq!(
        lint("플릿은 크다\n함대의 기준"),
        ["1 replace 플릿", "2 replace 플릿"]
    );
    assert_eq!(lint("BH-FDR을 썼다"), ["1 unexplained BH-FDR"]);
}
#[test]
fn latin_terms_match_whole_words_in_any_case() {
    assert_eq!(lint("rapid growth"), NONE);
    assert_eq!(lint("the API is new"), ["1 unexplained api"]);
}
#[test]
fn a_three_column_glossary_is_linted_as_explain_terms() {
    let glossary = TermList::from_csv(
        "_glossary.csv",
        "term,regex,gloss\nWilson 95%,Wilson ?95%,신뢰 구간\nT2T 편차,,같은 종류 설비 간 차이\n",
    )
    .unwrap();
    assert_eq!(
        lint_as("Wilson95% 기준", Format::Org, &glossary),
        ["1 unexplained Wilson 95%"]
    );
}

#[test]
fn a_three_column_glossary_is_read_as_explain_terms() {
    let t = TermList::from_csv(
        "_glossary.csv",
        "term,regex,gloss\nWilson 95%,Wilson ?95%,신뢰 구간\nT2T 편차,,같은 종류 설비 간 차이\n",
    )
    .unwrap();
    let got: Vec<_> = t.iter().map(|x| (x.term.as_str(), x.action)).collect();
    assert_eq!(
        got,
        [
            ("Wilson 95%", Action::Explain),
            ("T2T 편차", Action::Explain)
        ]
    );
}

#[test]
fn comments_and_a_bad_regex_are_handled() {
    let t = TermList::from_csv(
        "terms.csv",
        "term,regex,gloss,action,source\n# a comment\n커밋,,변경 기록,replace,review 2026-01\n",
    )
    .unwrap();
    let names: Vec<_> = t.iter().map(|x| x.term.as_str()).collect();
    assert_eq!(names, ["커밋"]);
    assert!(TermList::from_csv("terms.csv", "term,regex\nbad,(unclosed\n").is_err());
}

#[test]
fn code_urls_links_and_keyword_lines_are_not_prose() {
    let text = [
        "#+title: 커밋 기록",
        "see https://example.com/api/v1 now",
        "[[https://example.com/api][문서]] 참고",
        "[문서](https://example.com/api) 참고",
        "값은 =커밋= 과 ~api~ 와 `BH-FDR` 이다",
        "#+begin_src sql",
        "select 커밋 from api;",
        "#+end_src",
        "```",
        "BH-FDR",
        "```",
    ]
    .join("\n");
    assert_eq!(lint(&text), NONE);
}
#[test]
fn org_comment_lines_are_not_exported_text() {
    assert_eq!(
        lint("# TODO: 플릿 과 BH-FDR 확인\n#+begin_comment\n커밋\n#+end_comment"),
        NONE
    );
    assert_eq!(lint_md("# 플릿 현황"), ["1 replace 플릿"]);
}
#[test]
fn headings_and_tables_cannot_carry_an_explanation_but_still_get_replace_words() {
    assert_eq!(
        lint("* 플릿 현황\n| BH-FDR | 0.05 |\n본문에서 BH-FDR 을 쓴다."),
        ["1 replace 플릿", "3 unexplained BH-FDR"]
    );
    assert_eq!(lint_md("# 플릿 현황\n| 커밋 | 3 |"), ["1 replace 플릿"]);
}
#[test]
fn technical_sections_are_exempt_until_a_heading_at_the_same_level() {
    assert_eq!(
        lint("* 요약\n내용\n* 부록: 기술 담당자용\nBH-FDR 절차.\n** 세부\n커밋 3건.\n* 다음 계획\nBH-FDR 다시."),
        ["8 unexplained BH-FDR"]
    );
    for marker in ["참고 문헌", "대조 기준", "Appendix", "References"] {
        assert_eq!(
            lint_md(&format!("## {marker}\nBH-FDR\n## 끝\n")),
            NONE,
            "{marker}"
        );
    }
}
#[test]
fn markdown_bold_is_a_leak_in_org_and_html_but_not_in_markdown() {
    assert_eq!(lint("- **핵심**: 내용"), ["1 markdown-leak **"]);
    assert_eq!(lint_md("- **핵심**: 내용"), NONE);
    assert_eq!(lint("#+begin_example\n**x**\n#+end_example"), NONE);
    assert_eq!(
        lint_as("<p>**핵심**</p>", Format::Html, &terms()),
        ["1 markdown-leak **"]
    );
}
#[test]
fn html_skips_code_and_treats_headings_and_tables_as_labels() {
    let html = [
        "<html><head><style>.api{}</style></head><body>",
        "<h1>플릿 현황</h1>",
        "<p>BH-FDR 적용</p>",
        "<pre>커밋</pre><code>api</code>",
        "<table><tr><td>커밋</td></tr>",
        "</table>",
        "<script>var api = 1;</script>",
        "<p>커밋 3건</p>",
        "</body></html>",
    ]
    .join("\n");
    assert_eq!(
        lint_as(&html, Format::Html, &terms()),
        [
            "2 replace 플릿",
            "3 unexplained BH-FDR",
            "8 unexplained 커밋"
        ]
    );
}

#[test]
fn json_strings_are_prose_located_by_pointer_and_links_are_not() {
    let doc = r#"{"items": [{"title": "플릿 현황", "summary": "BH-FDR 적용", "key": "api-card", "url": "https://example.com/api", "sources": [{"id": "api"}]}]}"#;
    assert_eq!(
        lint_as(doc, Format::Json, &terms()),
        [
            "/items/0/title replace 플릿",
            "/items/0/summary unexplained BH-FDR"
        ]
    );
}

#[test]
fn two_bold_marks_on_one_line_print_one_leak() {
    assert_eq!(lint("**a** **b**"), ["1 markdown-leak **"]);
    assert_eq!(
        lint("**a** **b**\n**c**"),
        ["1 markdown-leak **", "2 markdown-leak **"]
    );
}
