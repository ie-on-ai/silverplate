//! Word lists: reading them like `csv.DictReader` and matching a term in text.

use crate::csv::read_rows;
use crate::CheckError;
use crate::py::{is_ascii_alnum_ci, is_hangul_syllable, lstrip, splitlines, strip};
use std::fmt;
use std::ops::Range;

/// What a listed term asks of the writer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Explain,
    Replace,
    /// Matches silence other rows' findings inside them; never a finding itself.
    Keep,
}

/// The reader a row is written for. A row with no audience applies to all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Audience {
    #[default]
    Management,
    Engineer,
}

impl Audience {
    pub fn from_name(name: &str) -> Option<Audience> {
        match name {
            "management" => Some(Audience::Management),
            "engineer" => Some(Audience::Engineer),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Audience::Management => "management",
            Audience::Engineer => "engineer",
        }
    }
}

/// One word-list row, with its compiled matcher.
#[derive(Debug, Clone)]
pub struct Term {
    pub term: String,
    pub regex: String,
    pub gloss: String,
    pub action: Action,
    /// Who the row is for; `None` means every audience.
    pub audience: Option<Audience>,
    pub source: String,
    /// Which text of a unit the row is matched against.
    pub scope: Scope,
    matcher: Matcher,
}

/// What a row is matched against: the prose (links reduced to their text, code and URLs
/// removed), or the raw line, which keeps code spans, link targets and HTML attributes (for a
/// row about paths, such as `.md` references).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    Prose,
    Raw,
}

/// How much of the text one search covers once a row has run out of backtracking steps.
/// fancy-regex counts its steps over a whole search, from every start position, so in one search
/// over a long text a row that opens with lookbehinds runs out on ordinary text past about 50 KB.
/// Searching that row a window at a time keeps the step limit a guard against a row whose own
/// matching runs away, not a limit on the length of the text.
const WINDOW: usize = 8 * 1024;
/// How far each window reaches back into the one before. A match is taken from a window only if
/// it starts before this tail, or the window reaches the end of the text, so a match shorter than
/// this is never cut or lost at a window's edge.
const OVERLAP: usize = 1024;

#[derive(Debug, Clone)]
struct Matcher {
    core: fancy_regex::Regex,
    /// A preceding ASCII letter or digit also blocks a match (Hangul always does).
    block_alnum_before: bool,
    /// A following ASCII letter or digit blocks a match.
    block_alnum_after: bool,
}

impl Matcher {
    fn new(term: &str, regex: &str) -> Result<Matcher, fancy_regex::Error> {
        let (pattern, before, after) = if !regex.is_empty() {
            (format!("(?i)(?:{regex})"), true, false)
        } else if term.is_ascii() {
            (format!("(?i){}", fancy_regex::escape(term)), true, true)
        } else {
            (fancy_regex::escape(term).into_owned(), false, false)
        };
        Ok(Matcher {
            core: fancy_regex::Regex::new(&pattern)?,
            block_alnum_before: before,
            block_alnum_after: after,
        })
    }

    /// The first match at or after `pos`, from one search over the rest of the text, as before.
    /// If that search runs out of backtracking steps on more than one window of text, the rest of
    /// the text is searched a window at a time instead, and `windowed` stays set for it.
    fn find_from(&self, text: &str, pos: usize, windowed: &mut bool) -> Result<Option<Range<usize>>, fancy_regex::Error> {
        if !*windowed {
            match self.core.find_from_pos(text, pos) {
                Err(fancy_regex::Error::RuntimeError(fancy_regex::RuntimeError::BacktrackLimitExceeded))
                    if text.len() - pos > WINDOW => *windowed = true,
                found => return found.map(|m| m.map(|m| m.range())),
            }
        }
        self.find_windowed(text, pos)
    }

    /// The first match at or after `pos`, searched a window at a time; lookaround sees the whole
    /// text. It is the match one search finds, for a match shorter than `OVERLAP`.
    fn find_windowed(&self, text: &str, pos: usize) -> Result<Option<Range<usize>>, fancy_regex::Error> {
        let mut from = pos;
        loop {
            let end = text.floor_char_boundary(from.saturating_add(WINDOW));
            let found = self.core.find_input(fancy_regex::RegexInput::new(text).range(from..end))?;
            if end == text.len() {
                return Ok(found.map(|m| m.range()));
            }
            let tail = text.floor_char_boundary(end - OVERLAP);
            match found {
                Some(m) if m.start() < tail => return Ok(Some(m.range())),
                _ => from = tail,
            }
        }
    }

    fn bounded(&self, text: &str, m: Range<usize>) -> bool {
        let blocked_before = matches!(text[..m.start].chars().next_back(),
            Some(c) if is_hangul_syllable(c) || self.block_alnum_before && is_ascii_alnum_ci(c));
        let blocked_after = self.block_alnum_after
            && matches!(text[m.end..].chars().next(), Some(c) if is_ascii_alnum_ci(c));
        !blocked_before && !blocked_after
    }
}

impl Term {
    /// Compile one row's literal term or regex using the exact matcher `TermList` uses.
    pub fn compile(list: &str, term: &str, regex: &str) -> Result<Term, TermError> {
        let matcher = Matcher::new(term, regex).map_err(|e| TermError {
            list: list.to_string(),
            term: term.to_string(),
            reason: format!("bad regex: {e}"),
        })?;
        Ok(Term {
            term: term.to_string(),
            regex: regex.to_string(),
            gloss: String::new(),
            action: Action::Replace,
            audience: None,
            source: String::new(),
            scope: Scope::Prose,
            matcher,
        })
    }

    /// Every match, in order, or one runtime error followed by termination.
    pub fn find_iter<'t>(&'t self, text: &'t str) -> impl Iterator<Item = Result<Range<usize>, CheckError>> + 't {
        let mut pos = 0;
        let mut done = false;
        let mut windowed = false;
        std::iter::from_fn(move || {
            while !done && pos <= text.len() {
                let (start, end) = match self.matcher.find_from(text, pos, &mut windowed) {
                    Ok(Some(m)) => (m.start, m.end),
                    Ok(None) => { done = true; break; }
                    Err(e) => {
                        done = true;
                        return Some(Err(CheckError(format!("term {}: matching failed: {e}", self.term))));
                    }
                };
                let step_past_start =
                    |from: usize| text[from..].chars().next().map(|c| from + c.len_utf8());
                if self.matcher.bounded(text, start..end) {
                    match if end > start {
                        Some(end)
                    } else {
                        step_past_start(start)
                    } {
                        Some(next) => pos = next,
                        None => done = true,
                    }
                    return Some(Ok(start..end));
                }
                match step_past_start(start) {
                    Some(next) => pos = next,
                    None => done = true,
                }
            }
            None
        })
    }
}

/// A word list failed to load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermError {
    pub list: String,
    pub term: String,
    pub reason: String,
}

impl fmt::Display for TermError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}: {}", self.list, self.term, self.reason)
    }
}

impl std::error::Error for TermError {}

/// An ordered set of terms.
#[derive(Debug, Clone, Default)]
pub struct TermList {
    terms: Vec<Term>,
}

impl TermList {
    pub fn new() -> TermList {
        TermList::default()
    }

    /// Read a list like `load_terms`. `name` appears only in error messages.
    pub fn from_csv(name: &str, text: &str) -> Result<TermList, TermError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let lines = splitlines(text)
            .into_iter()
            .map(|r| &text[r])
            .filter(|l| !lstrip(l).starts_with('#'));
        let mut rows = read_rows(lines).into_iter();
        let header = rows.next().unwrap_or_default();
        let mut list = TermList::new();
        for row in rows.filter(|r| !r.is_empty()) {
            // DictReader: the last header position holding a name decides;
            // a row that does not reach it leaves the value empty.
            let get = |key: &str| {
                header
                    .iter()
                    .rposition(|h| h == key)
                    .and_then(|pos| row.get(pos))
                    .map_or("", |v| strip(v))
            };
            let term_text = get("term");
            if term_text.is_empty() {
                continue;
            }
            let term_error = |reason: String| TermError {
                list: name.to_string(),
                term: term_text.to_string(),
                reason,
            };
            let action = match get("action") {
                "" | "explain" => Action::Explain,
                "replace" => Action::Replace,
                "keep" => Action::Keep,
                _ => return Err(term_error("action must be explain, replace or keep".into())),
            };
            let audience = match get("audience") {
                "" => None,
                name => Some(Audience::from_name(name).ok_or_else(|| {
                    term_error("audience must be management, engineer or empty".into())
                })?),
            };
            let scope = match get("scope") {
                "" => Scope::Prose,
                "raw" => Scope::Raw,
                _ => return Err(term_error("scope must be raw or empty".into())),
            };
            let regex = get("regex");
            let matcher = Matcher::new(term_text, regex)
                .map_err(|e| term_error(format!("bad regex: {e}")))?;
            list.terms.push(Term {
                term: term_text.to_string(),
                regex: regex.to_string(),
                gloss: get("gloss").to_string(),
                action,
                audience,
                source: get("source").to_string(),
                scope,
                matcher,
            });
        }
        Ok(list)
    }

    /// Keep the rows for this audience and the rows that name none, in order.
    pub fn for_audience(self, audience: Audience) -> TermList {
        TermList {
            terms: self
                .terms
                .into_iter()
                .filter(|t| t.audience.is_none_or(|a| a == audience))
                .collect(),
        }
    }

    pub fn extend(&mut self, other: TermList) {
        self.terms.extend(other.terms);
    }

    /// Merge a later list over this one: the later list's rows for a word
    /// (ASCII case ignored) replace EVERY earlier row for that word, at the
    /// first such row's position; the later list's own duplicates are all kept,
    /// in their order. Words the earlier list lacks are appended.
    pub fn overlay(&mut self, later: TermList) {
        let mut order: Vec<String> = Vec::new();
        let mut groups: std::collections::HashMap<String, Vec<Term>> =
            std::collections::HashMap::new();
        for row in later.terms {
            let key = row.term.to_ascii_lowercase();
            if !groups.contains_key(&key) {
                order.push(key.clone());
            }
            groups.entry(key).or_default().push(row);
        }
        let mut merged = Vec::with_capacity(self.terms.len());
        for t in std::mem::take(&mut self.terms) {
            match groups.remove(&t.term.to_ascii_lowercase()) {
                Some(rows) => merged.extend(rows),
                None => {
                    let key = t.term.to_ascii_lowercase();
                    // A word already replaced earlier in this pass: drop the stale row.
                    if !order.contains(&key) {
                        merged.push(t);
                    }
                }
            }
        }
        for key in order {
            if let Some(rows) = groups.remove(&key) {
                merged.extend(rows);
            }
        }
        self.terms = merged;
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Term> {
        self.terms.iter()
    }

    pub fn len(&self) -> usize {
        self.terms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(csv: &str) -> TermList {
        TermList::from_csv("t.csv", csv).unwrap()
    }
    fn hits(t: &TermList, text: &str) -> Vec<(String, std::ops::Range<usize>)> {
        t.iter()
            .flat_map(|term| term.find_iter(text).map(move |r| (term.term.clone(), r.unwrap())))
            .collect()
    }
    #[test]
    fn a_list_reads_like_dictreader() {
        let t = list("\u{feff}term,regex,gloss,action,source\n  # note\n플릿,,전장비,replace\n커밋\n,,ignored\nAPI,, 응용 , ,x,extra\n");
        let got: Vec<_> = t
            .iter()
            .map(|x| {
                (
                    x.term.as_str(),
                    x.action,
                    x.gloss.as_str(),
                    x.source.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("플릿", Action::Replace, "전장비", ""),
                ("커밋", Action::Explain, "", ""),
                ("API", Action::Explain, "응용", "x")
            ]
        );
    }
    #[test]
    fn a_duplicate_header_the_row_does_not_reach_is_empty() {
        assert!(list("term,term,x\na\n").is_empty());
        assert!(list("term,x,term\na\n").is_empty());
        let t = list("term,x,term\na,b,c\n");
        assert_eq!(t.iter().map(|x| x.term.as_str()).collect::<Vec<_>>(), ["c"]);
    }
    #[test]
    fn a_blank_first_line_loads_nothing() {
        assert!(list("\nterm\n플릿\n").is_empty());
    }
    #[test]
    fn load_errors_name_the_list_and_the_term() {
        let e = TermList::from_csv("t.csv", "term,action\n커밋,Replace\n").unwrap_err();
        assert_eq!(
            e.to_string(),
            "t.csv: 커밋: action must be explain, replace or keep"
        );
        let e = TermList::from_csv("t.csv", "term,regex\nbad,(unclosed\n").unwrap_err();
        assert!(e.to_string().starts_with("t.csv: bad: bad regex: "));
    }
    #[test]
    fn boundaries_and_case_follow_python() {
        let t = list("term\n커밋\nT2T 편차\ngit\n");
        assert_eq!(
            hits(&t, "a커밋 t2t 편차 gitlab ſgit"),
            [("커밋".into(), 1..7)]
        );
    }
    #[test]
    fn regex_rows_keep_their_own_lookaround() {
        let t = list("term,regex,gloss,action\np95,(?<![A-Za-z0-9])p(50|90|95|99)(?![0-9]),,replace\nW30,(?<![A-Za-z0-9])W[1-5]?[0-9](?![0-9A-Za-z]),,replace\n");
        assert_eq!(
            hits(&t, "P95 지연, p950, xp95, W30부터, W300"),
            [("p95".into(), 0..3), ("W30".into(), 24..27)]
        );
    }
    #[test]
    fn a_rejected_start_retries_one_character_later() {
        assert_eq!(hits(&list("term\naa\n"), "baaa aa"), [("aa".into(), 5..7)]);
    }
    /// A row that opens with lookbehinds, so fancy-regex runs it in its backtracking engine.
    fn prior_to() -> TermList {
        list("term,regex,gloss,action\nprior to,(?<!\\bthe )(?<!\\ba )(?<!\\bthis )(?<!\\bthat )(?<!\\bour )(?<!\\bits )\\bprior to\\b,before,replace\n")
    }
    #[test]
    fn a_lookbehind_row_still_matches_at_the_end_of_a_long_text() {
        let text = format!("{}We met prior to the launch.", "The team reviewed the results. ".repeat(8000));
        let at = text.len() - "prior to the launch.".len();
        assert_eq!(hits(&prior_to(), &text), [("prior to".into(), at..at + 8)]);
    }
    #[test]
    fn a_long_match_is_never_cut() {
        // A keep row for a quoted line covers the whole line, however long.
        let text = format!("> {}", "ab ".repeat(3000));
        assert_eq!(hits(&list("term,regex,gloss,action\nquote,^>.*,,keep\n"), &text), [("quote".into(), 0..text.len())]);
    }
    #[test]
    fn a_runaway_row_still_fails_in_a_long_text() {
        let t = list("term,regex,gloss,action\nprobe,(a|aa)+\\1$,plain,replace\n");
        let text = format!("{}{}!", "x ".repeat(30_000), "a".repeat(40));
        assert!(t.iter().next().unwrap().find_iter(&text).any(|r| r.is_err()));
    }
    /// Every match of the first row, searched a window at a time from the start.
    fn windowed_hits(t: &TermList, text: &str) -> Vec<(usize, usize)> {
        let m = &t.iter().next().unwrap().matcher;
        let (mut out, mut pos) = (Vec::new(), 0);
        while let Some(r) = m.find_windowed(text, pos).unwrap() {
            pos = r.end.max(r.start + 1);
            out.push((r.start, r.end));
        }
        out
    }
    #[test]
    fn a_window_does_not_take_a_shorter_choice_for_a_match_across_its_edge() {
        // At WINDOW - 4 the row prefers "prab zz", which crosses the first window's edge; the
        // first window alone offers the shorter choice "pr".
        let t = list("term,regex,gloss,action\npr,(?<!\\bthe )(?:pr\\w+ zz(?!q)|pr),,replace\n");
        let at = WINDOW - 4;
        let text = format!("{}prab zz {}", "x ".repeat(at / 2), "y ".repeat(10));
        assert_eq!(windowed_hits(&t, &text), [(at, at + 7)]);
    }
    #[test]
    fn windows_find_far_apart_matches_once_each() {
        let gap = "x ".repeat(10_000);
        let text = format!("{gap}prior to {gap}prior to {gap}prior to");
        let starts = [gap.len(), 2 * gap.len() + 9, 3 * gap.len() + 18];
        assert_eq!(windowed_hits(&prior_to(), &text), starts.map(|s| (s, s + 8)));
    }
    #[test]
    fn a_window_sees_the_text_before_it() {
        // The second window starts at WINDOW - OVERLAP, right after "the ".
        let at = WINDOW - OVERLAP;
        let text = format!("{}the prior to {}", "x ".repeat((at - 4) / 2), "y ".repeat(WINDOW));
        assert_eq!(&text[at..at + 8], "prior to");
        assert!(windowed_hits(&prior_to(), &text).is_empty());
    }
    #[test]
    fn extend_keeps_the_first_list_ahead_of_the_second() {
        let mut t = list("term\nb\nd\n");
        t.extend(list("term\nc\na\n"));
        assert_eq!(t.len(), 4);
        assert_eq!(
            t.iter().map(|x| x.term.as_str()).collect::<Vec<_>>(),
            ["b", "d", "c", "a"]
        );
        assert_eq!(
            hits(&t, "a b c d"),
            [
                ("b".into(), 2..3),
                ("d".into(), 6..7),
                ("c".into(), 4..5),
                ("a".into(), 0..1)
            ]
        );
    }
    #[test]
    fn overlay_replaces_the_same_word_in_place() {
        let mut t = list("term,regex,gloss,action\na,,old,replace\nb,,,explain\n");
        t.overlay(list(
            "term,regex,gloss,action\na,,new,replace\nc,,,explain\n",
        ));
        assert_eq!(
            t.iter().map(|x| x.term.as_str()).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert_eq!(t.iter().next().unwrap().gloss, "new");
    }
    #[test]
    fn overlay_treats_ascii_case_as_the_same_word() {
        let mut t = list("term,regex,gloss,action\nCommit,,,explain\n");
        t.overlay(list("term,regex,gloss,action\ncommit,,개선 이력,replace\n"));
        assert_eq!(t.len(), 1);
        assert_eq!(t.iter().next().unwrap().action, Action::Replace);
    }
    #[test]
    fn overlay_keeps_a_later_lists_own_duplicates() {
        let mut t = list("term,regex,gloss,action\n플릿,,옛말,replace\n");
        t.overlay(list(
            "term,regex,gloss,action\n플릿,,첫째,replace\n플릿,,둘째,replace\n",
        ));
        let glosses: Vec<_> = t.iter().map(|x| x.gloss.as_str()).collect();
        assert_eq!(glosses, ["첫째", "둘째"]);
    }
    #[test]
    fn overlay_replaces_every_earlier_row_for_the_word() {
        let mut t = list(
            "term,regex,gloss,action\n플릿,,옛말1,replace\nb,,,explain\n플릿,,옛말2,replace\n",
        );
        t.overlay(list("term,regex,gloss,action\n플릿,,새말,replace\n"));
        let rows: Vec<_> = t
            .iter()
            .map(|x| (x.term.as_str(), x.gloss.as_str()))
            .collect();
        assert_eq!(rows, [("플릿", "새말"), ("b", "")]);
    }
    #[test]
    fn overlay_can_turn_a_row_into_a_keep() {
        let mut t = list("term,regex,gloss,action\n플릿,,전장비,replace\n");
        t.overlay(list("term,regex,gloss,action\n플릿,,,keep\n"));
        assert!(crate::check("플릿 작업", crate::Format::Org, &t)
            .unwrap()
            .is_empty());
    }
    #[test]
    fn the_audience_column_reads_management_engineer_or_empty() {
        let t = list("term,regex,gloss,action,audience\na,,,,management\nb,,,,engineer\nc,,,,\n");
        let got: Vec<_> = t.iter().map(|x| x.audience).collect();
        assert_eq!(
            got,
            [Some(Audience::Management), Some(Audience::Engineer), None]
        );
        assert_eq!(list("term\nd\n").iter().next().unwrap().audience, None);
    }
    #[test]
    fn an_unknown_audience_is_an_error_naming_the_row() {
        for csv in [
            "term,audience\na,Management\n",
            "term,audience\na,engineers\n",
        ] {
            let e = TermList::from_csv("t.csv", csv).unwrap_err();
            assert_eq!(
                e.to_string(),
                "t.csv: a: audience must be management, engineer or empty"
            );
        }
    }
    #[test]
    fn for_audience_keeps_shared_rows_and_that_audiences_rows() {
        let csv = "term,audience\na,management\nb,engineer\nc,\n";
        let names = |t: TermList| t.iter().map(|x| x.term.clone()).collect::<Vec<_>>();
        assert_eq!(
            names(list(csv).for_audience(Audience::Management)),
            ["a", "c"]
        );
        assert_eq!(
            names(list(csv).for_audience(Audience::Engineer)),
            ["b", "c"]
        );
    }
    #[test]
    fn audience_names_round_trip() {
        for a in [Audience::Management, Audience::Engineer] {
            assert_eq!(Audience::from_name(a.as_str()), Some(a));
        }
        assert_eq!(Audience::from_name("Management"), None);
    }
    #[test]
    fn the_scope_column_reads_raw_or_empty() {
        let t = list("term,regex,scope\na,,raw\nb,,\n");
        let got: Vec<_> = t.iter().map(|x| x.scope).collect();
        assert_eq!(got, [Scope::Raw, Scope::Prose]);
        assert_eq!(list("term\nd\n").iter().next().unwrap().scope, Scope::Prose);
        let e = TermList::from_csv("t.csv", "term,scope\na,code\n").unwrap_err();
        assert_eq!(e.to_string(), "t.csv: a: scope must be raw or empty");
    }
    #[test]
    fn a_raw_row_sees_code_spans_and_link_targets_a_prose_row_does_not() {
        let md = "상세는 `docs/a-report.md` 에 있다.\n[상세](docs/b-report.md) 참조.\n본문은 docs/c.md 에 있다.\n";
        let rx = r"[A-Za-z0-9_./-]*[A-Za-z0-9_]\.md\b";
        let raw = list(&format!("term,regex,action,scope\n.md 경로,{rx},replace,raw\n"));
        let prose = list(&format!("term,regex,action\n.md 경로,{rx},replace\n"));
        let lines = |t: &TermList| {
            crate::check(md, crate::Format::Markdown, t)
                .unwrap()
                .iter()
                .filter(|f| !f.repeat)
                .map(|f| f.location.clone())
                .collect::<Vec<_>>()
        };
        use crate::Where::Line;
        assert_eq!(lines(&raw), [Line(1), Line(2), Line(3)]);
        assert_eq!(lines(&prose), [Line(3)]);
    }
    #[test]
    fn a_raw_row_in_html_sees_the_href() {
        let html = "<p>상세는 <a href=\"docs/a-report.md\">보고서</a>에 있다.</p>\n";
        let t = list("term,regex,action,scope\n.md 경로,[A-Za-z0-9_./-]*[A-Za-z0-9_]\\.md\\b,replace,raw\n");
        assert_eq!(crate::check(html, crate::Format::Html, &t).unwrap().len(), 1);
    }
    #[test]
    fn compile_builds_a_literal_or_regex_term_and_rejects_bad_regex() {
        let lit = Term::compile("voice", "provide", "").unwrap();
        assert_eq!(lit.term, "provide");
        assert_eq!(lit.regex, "");
        assert_eq!(lit.action, Action::Replace);
        assert_eq!(lit.scope, Scope::Prose);
        assert_eq!(lit.audience, None);
        assert_eq!(
            lit.find_iter("Please provide it, not provided.").map(|r| r.unwrap()).collect::<Vec<_>>(),
            std::slice::from_ref(&(7..14))
        );
        let rx = Term::compile("voice", "provide", r"provid(?:e[ds]?|ing)\b").unwrap();
        let hits: Vec<&str> = rx
            .find_iter("We provide, it provides, provided, providing, provider.")
            .map(|r| {
                let range = r.unwrap();
                &"We provide, it provides, provided, providing, provider."[range]
            })
            .collect();
        assert_eq!(hits, ["provide", "provides", "provided", "providing"]);
        let err = Term::compile("voice/en.csv", "provide", "(unclosed").unwrap_err();
        assert_eq!(err.list, "voice/en.csv");
        assert_eq!(err.term, "provide");
    }
}
