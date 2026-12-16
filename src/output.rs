//! The two output formats, matching Python's `print` and `json.dumps`.

use silverplate_core::Finding;

/// `path:where: kind: term` plus ` → gloss` when there is a gloss; one line each.
pub fn text(results: &[(String, Finding)]) -> String {
    let mut out = String::new();
    for (path, finding) in results {
        out.push_str(&format!(
            "{path}:{}: {}: {}",
            finding.location,
            finding.kind.as_str(),
            finding.term
        ));
        if !finding.gloss.is_empty() {
            out.push_str(" → ");
            out.push_str(&finding.gloss);
        }
        out.push('\n');
    }
    out
}

/// One finding as the JSON object both `--json` and the MCP tools use.
pub fn finding_json(path: &str, finding: &Finding) -> serde_json::Value {
    let location = match &finding.location {
        silverplate_core::Where::Line(n) => serde_json::json!(n),
        silverplate_core::Where::Pointer(p) => serde_json::json!(p),
    };
    serde_json::json!({
        "file": path,
        "where": location,
        "kind": finding.kind.as_str(),
        "term": finding.term,
        "gloss": finding.gloss,
    })
}

fn quote(s: &str) -> String {
    serde_json::to_string(s).expect("a string always serializes")
}

/// `json.dumps([...], ensure_ascii=False)` followed by a newline.
pub fn json(results: &[(String, Finding)]) -> String {
    let items: Vec<String> = results
        .iter()
        .map(|(path, finding)| {
            let location = match &finding.location {
                silverplate_core::Where::Line(n) => n.to_string(),
                silverplate_core::Where::Pointer(p) => quote(p),
            };
            format!(
                "{{\"file\": {}, \"where\": {location}, \"kind\": {}, \"term\": {}, \"gloss\": {}}}",
                quote(path),
                quote(finding.kind.as_str()),
                quote(&finding.term),
                quote(&finding.gloss)
            )
        })
        .collect();
    format!("[{}]\n", items.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use silverplate_core::{Finding, Kind, Severity, Where};

    fn finding(kind: Kind, term: &str, gloss: &str, location: Where) -> Finding {
        Finding {
            rule: "jargon",
            kind,
            term: term.into(),
            gloss: gloss.into(),
            source: String::new(),
            severity: Severity::Warning,
            location,
            span: None,
            repeat: false,
        }
    }

    fn sample() -> Vec<(String, Finding)> {
        vec![
            (
                "a.org".into(),
                finding(Kind::Replace, "플릿", "전장비\x1f\u{2028}/", Where::Line(1)),
            ),
            (
                "b.json".into(),
                finding(Kind::Unexplained, "커밋", "", Where::Pointer("/a".into())),
            ),
        ]
    }

    #[test]
    fn json_output_matches_python_json_dumps() {
        let want = "[{\"file\": \"a.org\", \"where\": 1, \"kind\": \"replace\", \"term\": \"플릿\", \"gloss\": \"전장비\\u001f\u{2028}/\"}, {\"file\": \"b.json\", \"where\": \"/a\", \"kind\": \"unexplained\", \"term\": \"커밋\", \"gloss\": \"\"}]\n";
        assert_eq!(json(&sample()), want);
        assert_eq!(json(&[]), "[]\n");
    }

    #[test]
    fn text_output_matches_python() {
        let mut results = sample();
        results[0].1.gloss = "전장비".into();
        assert_eq!(
            text(&results),
            "a.org:1: replace: 플릿 → 전장비\nb.json:/a: unexplained: 커밋\n"
        );
    }
}
