use silverplate_core::{check, Format, TermList};

#[test]
fn runtime_match_failure_is_not_clean() {
    for action in ["replace", "explain", "keep"] {
        for scope in ["", "raw"] {
            let csv = format!("term,regex,gloss,action,scope\nprobe,^(a|aa)+\\1$,plain,{action},{scope}\n");
            let terms = TermList::from_csv("test", &csv).unwrap();
            let error = check(&format!("{}!", "a".repeat(40)), Format::Markdown, &terms)
                .expect_err(&format!("{action}/{scope} must fail"));
            assert!(error.0.contains("probe"), "{error:?}");
            assert!(error.0.to_lowercase().contains("backtrack"), "{error:?}");
        }
    }
}

#[test]
fn runtime_failure_after_a_match_discards_partial_findings() {
    for action in ["replace", "explain", "keep"] {
        let csv = format!("term,regex,gloss,action\nprobe,ok|(a|aa)+\\1$,plain,{action}\n");
        let terms = TermList::from_csv("test", &csv).unwrap();
        assert!(check(&format!("ok {}!", "a".repeat(40)), Format::Markdown, &terms).is_err(), "{action}");
    }
}
