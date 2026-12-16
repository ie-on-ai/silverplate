//! The rules that look at one unit at a time.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::finding::{CheckError, Finding, Format, Kind, Severity};
use crate::markup::{MarkdownEmphasisRule, MarkdownTildeRule, OrgEmphasisRule};
use crate::prose::explained;
use crate::py::SPACE;
use crate::reader::{Unit, UnitKind};
use crate::terms::{Action, Scope, Term, TermList};

pub(crate) trait Rule {
    fn check(&mut self, unit: &Unit, out: &mut Vec<Finding>) -> Result<(), CheckError>;
}

/// Port of Python's `_Checker.check`.
pub(crate) struct JargonRule<'t> {
    terms: &'t TermList,
    /// Keyed by the term text, as in Python.
    seen: HashSet<String>,
}

impl<'t> JargonRule<'t> {
    pub(crate) fn new(terms: &'t TermList) -> JargonRule<'t> {
        JargonRule {
            terms,
            seen: HashSet::new(),
        }
    }
}

fn finding(
    term: &Term,
    kind: Kind,
    unit: &Unit,
    m: std::ops::Range<usize>,
    repeat: bool,
) -> Finding {
    let text = match term.scope {
        Scope::Prose => &unit.prose,
        Scope::Raw => &unit.raw,
    };
    Finding {
        rule: "jargon",
        kind,
        term: term.term.clone(),
        gloss: term.gloss.clone(),
        source: term.source.clone(),
        severity: match kind {
            Kind::Unexplained => Severity::Information,
            _ => Severity::Warning,
        },
        location: unit.location.clone(),
        span: unit.located.then(|| text.source_span(m)),
        repeat,
    }
}

impl Rule for JargonRule<'_> {
    fn check(&mut self, unit: &Unit, out: &mut Vec<Finding>) -> Result<(), CheckError> {
        let prose = unit.prose.as_str();
        let kept: Vec<std::ops::Range<usize>> = self
            .terms
            .iter()
            .filter(|t| t.action == Action::Keep)
            .flat_map(|t| t.find_iter(prose))
            .collect::<Result<_, _>>()?;
        let outside_keep =
            |m: &std::ops::Range<usize>| !kept.iter().any(|k| k.start <= m.start && m.end <= k.end);
        for term in self.terms.iter() {
            if term.action == Action::Keep {
                continue;
            }
            // Keep rows are prose matches, so they only cover prose rows.
            let (text, keep_applies) = match term.scope {
                Scope::Prose => (prose, true),
                Scope::Raw => (unit.raw.as_str(), false),
            };
            let checked = term.find_iter(text).collect::<Result<Vec<_>, _>>()?;
            let mut matches = checked.into_iter().filter(|m| !keep_applies || outside_keep(m));
            let Some(first) = matches.next() else {
                continue;
            };
            match term.action {
                Action::Keep => {}
                Action::Replace => {
                    out.push(finding(term, Kind::Replace, unit, first, false));
                    for m in matches {
                        out.push(finding(term, Kind::Replace, unit, m, true));
                    }
                }
                Action::Explain => {
                    if unit.kind == UnitKind::Label || self.seen.contains(&term.term) {
                        continue;
                    }
                    self.seen.insert(term.term.clone());
                    if !explained(text, first.start, first.end) {
                        out.push(finding(term, Kind::Unexplained, unit, first, false));
                    }
                }
            }
        }
        Ok(())
    }
}

static BOLD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"\*\*[^*{SPACE}][^*\n]*?\*\*")).unwrap());

/// Markdown bold left in a format that does not render it.
pub(crate) struct MarkdownLeakRule;

impl Rule for MarkdownLeakRule {
    fn check(&mut self, unit: &Unit, out: &mut Vec<Finding>) -> Result<(), CheckError> {
        for (n, m) in BOLD.find_iter(unit.raw.as_str()).enumerate() {
            out.push(Finding {
                rule: "markdown-leak",
                kind: Kind::MarkdownLeak,
                term: "**".to_string(),
                gloss: String::new(),
                source: String::new(),
                severity: Severity::Warning,
                location: unit.location.clone(),
                span: unit.located.then(|| unit.raw.source_span(m.range())),
                repeat: n > 0,
            });
        }
        Ok(())
    }
}

pub(crate) fn rules_for<'t>(format: Format, terms: &'t TermList) -> Vec<Box<dyn Rule + 't>> {
    match format {
        Format::Org => vec![
            Box::new(MarkdownLeakRule),
            Box::new(OrgEmphasisRule::default()),
            Box::new(JargonRule::new(terms)),
        ],
        Format::Html => vec![Box::new(MarkdownLeakRule), Box::new(JargonRule::new(terms))],
        Format::Markdown => vec![
            Box::new(MarkdownTildeRule::default()),
            Box::new(MarkdownEmphasisRule::default()),
            Box::new(JargonRule::new(terms)),
        ],
        Format::Text | Format::Json => vec![Box::new(JargonRule::new(terms))],
    }
}

#[cfg(test)]
mod tests {
    use crate::{check, Finding, Format, Kind, TermList, Where};

    fn run(csvs: &[&str], text: &str) -> Vec<Finding> {
        let mut terms = TermList::new();
        for (i, c) in csvs.iter().enumerate() {
            let list =
                TermList::from_csv(&format!("t{i}"), &format!("term,regex,gloss,action\n{c}\n"))
                    .unwrap();
            terms.extend(list);
        }
        check(text, Format::Org, &terms).unwrap()
    }

    #[test]
    fn a_kept_word_silences_a_regex_row_that_matches_it() {
        let text = "Outcome 과 KPI";
        let f = run(&["성과지표,Outcome|KPI,,replace", "Outcome,,,keep"], text);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].kind, Kind::Replace);
        let span = f[0].span.clone().unwrap();
        assert_eq!(&text[span], "KPI");
    }

    #[test]
    fn a_longer_finding_containing_a_kept_word_stays() {
        let f = run(&["Outcome KPI,,,replace", "KPI,,,keep"], "Outcome KPI 달성");
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].kind, Kind::Replace);
        assert_eq!(f[0].term, "Outcome KPI");
    }

    #[test]
    fn a_kept_match_is_not_a_first_use() {
        let f = run(
            &["커밋,,,explain", "커밋 이력,,,keep"],
            "커밋 이력 정리.\n커밋 했다.",
        );
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].kind, Kind::Unexplained);
        assert_eq!(f[0].location, Where::Line(2));
    }

    #[test]
    fn a_keep_row_alone_gives_no_finding() {
        assert!(run(&["Outcome,,,keep"], "Outcome").is_empty());
    }

    #[test]
    fn a_keep_also_silences_replace_in_labels() {
        assert!(run(&["플릿,,전장비,replace", "플릿,,,keep"], "* 플릿 현황\n").is_empty());
    }
}
