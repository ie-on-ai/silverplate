//! The core of Silver Plate: it turns text and word lists into findings.
//! It never touches the filesystem, environment, processes, network or clock.

mod csv;
mod finding;
mod language;
mod mapped;
mod markup;
mod prose;
mod py;
mod reader;
mod rules;
mod terms;

pub use csv::read_rows as read_csv_rows;
pub use finding::{cli_view, CheckError, Finding, Format, Kind, Severity, Where};
pub use language::{detect_language, Language};
pub use reader::skip::skip_marker_count;
pub use terms::{Action, Audience, Scope, Term, TermError, TermList};

/// One unit as the rules see it: its line, whether it is a label (a heading or a table row), and
/// its raw and prose text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocUnit {
    pub line: usize,
    pub label: bool,
    pub raw: String,
    pub prose: String,
}

/// The units `check` runs its rules on, in order, without blank prose lines. Blank label lines
/// (an HTML `<td>` or `<h4>` on a line of its own) are kept: their raw markup tells which
/// element the following lines belong to. JSON is not offered: its units are strings found by
/// pointer, not lines.
pub fn units(text: &str, format: Format) -> Result<Vec<DocUnit>, CheckError> {
    if format == Format::Json {
        return Err(CheckError("units are read from org, Markdown and HTML only".to_string()));
    }
    let units = reader::reader_for(format).read(text)?.units;
    Ok(units
        .into_iter()
        .filter_map(|u| {
            let Where::Line(line) = u.location else { return None };
            let prose = u.prose.as_str().to_string();
            let label = u.kind == reader::UnitKind::Label;
            if prose.trim().is_empty() && !label {
                return None;
            }
            Some(DocUnit { line, label, raw: u.raw.as_str().to_string(), prose })
        })
        .collect())
}

/// Cut `text` into units, run every rule on each, and collect the findings.
pub fn check(text: &str, format: Format, terms: &TermList) -> Result<Vec<Finding>, CheckError> {
    let read = reader::reader_for(format).read(text)?;
    let units = read.units;
    let mut rules = rules::rules_for(format, terms);
    let mut out = Vec::new();
    for unit in &units {
        for rule in rules.iter_mut() {
            rule.check(unit, &mut out)?;
        }
    }
    if let Some(off) = read.unclosed_off {
        out.push(Finding {
            rule: "skip-marker",
            kind: Kind::Markup,
            term: "silverplate: off".to_string(),
            gloss: reader::skip::SKIP_GLOSS.to_string(),
            source: String::new(),
            severity: Severity::Information,
            location: Where::Line(off.line),
            span: Some(off.span),
            repeat: false,
        });
    }
    // A span over several lines is found on its last line and reported on its first; the sort
    // is stable, so findings on one line keep their order (and JSON, which has no lines, its).
    out.sort_by_key(|f| match f.location {
        Where::Line(line) => line,
        Where::Pointer(_) => 0,
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms() -> TermList {
        TermList::from_csv("test", "term,regex,gloss,action\nBH-FDR,,다중 검정 보정,explain\n플릿,플릿|함대,전장비,replace\n커밋,,,explain\napi,,,explain\n").unwrap()
    }

    #[test]
    fn every_occurrence_is_found_and_the_cli_view_keeps_one_per_line() {
        let found = check("가 플릿 플릿 함대", Format::Org, &terms()).unwrap();
        assert_eq!(found.len(), 3);
        assert!(found.iter().all(|f| f.kind == Kind::Replace));
        let spans: Vec<_> = found.iter().map(|f| f.span.clone()).collect();
        assert_eq!(spans, [Some(4..10), Some(11..17), Some(18..24)]);
        let repeats: Vec<_> = found.iter().map(|f| f.repeat).collect();
        assert_eq!(repeats, [false, true, true]);
        assert_eq!(cli_view(&found).count(), 1);
    }

    #[test]
    fn an_off_without_on_skips_to_the_end_and_says_so() {
        let f = check("플릿\n<!-- silverplate: off -->\n플릿\n", Format::Markdown, &terms()).unwrap();
        assert_eq!(f.len(), 2, "{f:?}");
        assert_eq!((f[1].rule, f[1].kind, f[1].severity), ("skip-marker", Kind::Markup, Severity::Information));
        assert_eq!(f[1].location, Where::Line(2));
        assert_eq!(f[1].span, Some(7..32));
        let pre = "<pre>플릿 코드\n</pre>\r\n<!-- silverplate: off -->\r\n<p>플릿</p>\r\n";
        let f = check(pre, Format::Html, &terms()).unwrap();
        let at = pre.find("<!-- silverplate").unwrap();
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].span, Some(at..at + "<!-- silverplate: off -->".len()));
        let html = "<p>플릿</p>\n<!-- silverplate: off -->\n<p>플릿</p>\n<!-- silverplate: on -->\n<p>플릿</p>\n";
        let lines: Vec<_> = check(html, Format::Html, &terms()).unwrap().iter().map(|f| f.location.clone()).collect();
        assert_eq!(lines, [Where::Line(1), Where::Line(5)]);
    }

    #[test]
    fn findings_are_in_line_order() {
        // The tilde pair is found on line 3 and reported on line 1, its opener's line.
        let found = check("~a 플릿\n플릿\nb~\n", Format::Markdown, &terms()).unwrap();
        let got: Vec<_> = found.iter().map(|f| (f.location.clone(), f.rule)).collect();
        assert_eq!(
            got,
            [(Where::Line(1), "jargon"), (Where::Line(1), "markdown-tilde"), (Where::Line(2), "jargon")]
        );
    }

    #[test]
    fn txt_is_plain_text() {
        assert_eq!(Format::from_suffix(".txt"), Format::Text);
        assert_eq!(Format::from_suffix(".TXT"), Format::Text);
        assert_eq!(Format::from_name("txt"), Some(Format::Text));
        assert_eq!(Format::from_suffix(""), Format::Markdown);
        assert_eq!(Kind::Markup.as_str(), "markup");
    }

    #[test]
    fn text_reads_like_markdown() {
        let doc = "# 제목\n\n플릿 현황\n```\n플릿\n```\n";
        assert_eq!(check(doc, Format::Text, &terms()).unwrap(), check(doc, Format::Markdown, &terms()).unwrap());
    }

    #[test]
    fn format_from_suffix_and_name() {
        assert_eq!(Format::from_suffix(".ORG"), Format::Org);
        assert_eq!(Format::from_suffix(".htm"), Format::Html);
        assert_eq!(Format::from_suffix(".html"), Format::Html);
        assert_eq!(Format::from_suffix(".Json"), Format::Json);
        assert_eq!(Format::from_suffix(".md"), Format::Markdown);
        assert_eq!(Format::from_suffix(""), Format::Markdown);
        assert_eq!(Format::from_name("txt"), Some(Format::Text));
        assert_eq!(Format::from_name("org"), Some(Format::Org));
        assert_eq!(Format::from_name("md"), Some(Format::Markdown));
        assert_eq!(Format::from_name("html"), Some(Format::Html));
        assert_eq!(Format::from_name("json"), Some(Format::Json));
        assert_eq!(Format::from_name("pdf"), None);
    }
}
