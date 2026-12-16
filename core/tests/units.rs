//! The public view of the reader units that `check` runs its rules on.

use silverplate_core::{units, DocUnit, Format};

fn view(text: &str, format: Format) -> Vec<(usize, bool, String)> {
    units(text, format)
        .unwrap()
        .into_iter()
        .map(|DocUnit { line, label, prose, .. }| (line, label, prose))
        .collect()
}

#[test]
fn units_follow_the_reader() {
    let got = view("# 보고\n결론이다.\n\n## 부록\n숨김.\n## 다음\n보인다.\n", Format::Markdown);
    let lines: Vec<usize> = got.iter().map(|u| u.0).collect();
    assert!(!lines.contains(&5), "the 부록 section is exempt: {got:?}");
    assert!(!lines.contains(&3), "blank lines are dropped: {got:?}");
    assert_eq!(got.iter().filter(|u| !u.1).map(|u| (u.0, u.2.as_str())).collect::<Vec<_>>(),
               [(2, "결론이다."), (7, "보인다.")]);
    assert_eq!(got.iter().filter(|u| u.1).map(|u| u.0).collect::<Vec<_>>(), [1, 6]);
}

#[test]
fn org_drawers_and_blocks_are_skipped() {
    let org = "#+TITLE: x\n* 제목\n:PROPERTIES:\n:ID: 1\n:END:\n#+begin_src sh\necho 안녕.\n#+end_src\n본문이다.\n";
    let got = view(org, Format::Org);
    assert!(got.iter().all(|u| !u.2.contains("안녕") && !u.2.contains("TITLE") && !u.2.contains(":ID:")), "{got:?}");
    assert_eq!(got.iter().filter(|u| !u.1).map(|u| u.2.as_str()).collect::<Vec<_>>(), ["본문이다."]);
    assert_eq!(got.iter().filter(|u| u.1).map(|u| u.0).collect::<Vec<_>>(), [2]);
}

#[test]
fn html_blanks_code() {
    let got = view("<p>보인다.</p>\n<pre>숨김.</pre>\n", Format::Html);
    assert!(got.iter().all(|u| !u.2.contains("숨김")), "{got:?}");
    assert!(got.iter().any(|u| u.2.contains("보인다.")), "{got:?}");
}

#[test]
fn json_is_not_read() {
    assert!(units("{}", Format::Json).is_err());
}
