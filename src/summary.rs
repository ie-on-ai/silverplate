//! `silverplate record`: what happened to the findings, read from the local record.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};

use clap::Args;
use serde::Serialize;

use crate::lists::Loaded;
use crate::record::Entry;

#[derive(Args)]
#[command(
    after_help = "Known limits: a finding whose paragraph was deleted counts as accepted; a file \
checked for two readers or with different chosen packs counts in both; and checking the same file \
from folders with different project settings can show findings as \"lists changed\". The lists \
include the program: restart the editor and AI apps after an install, or their servers and the new \
command line take turns showing findings as \"lists changed\"."
)]
pub struct RecordArgs {
    /// Count only checks made on or after this day, YYYY-MM-DD (your local midnight).
    #[arg(long, value_name = "DATE", value_parser = parse_date)]
    since: Option<jiff::civil::Date>,

    /// Print the summary as JSON.
    #[arg(long)]
    json: bool,
}

pub(crate) fn parse_date(s: &str) -> Result<jiff::civil::Date, String> {
    s.parse().map_err(|_| format!("{s}: expected YYYY-MM-DD"))
}

/// What happened to the findings of one rule.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Rule {
    pub term: String,
    pub fired: usize,
    pub accepted: usize,
    pub overridden: usize,
    pub lists_changed: usize,
    pub left: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct PackRules {
    pub pack: String,
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Overridden {
    pub term: String,
    pub overridden: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Summary {
    /// The first day counted (`YYYY-MM-DD`); `None` is the whole record.
    pub since: Option<String>,
    pub checks: usize,
    pub command_line: usize,
    pub ai_apps: usize,
    pub editor: usize,
    pub personal_rows_added: usize,
    pub packs: Vec<PackRules>,
    pub most_overridden: Vec<Overridden>,
    /// The rows added in the period and not removed since, as `describe (scope, date)`.
    pub your_rows: Vec<String>,
    /// Rows of the current lists (not `keep`) with no finding in the period; `None` when the
    /// lists could not be loaded.
    pub never_fired: Option<usize>,
}

pub(crate) fn summarize(
    entries: &[Entry],
    since: Option<jiff::civil::Date>,
    current: &Loaded,
) -> Summary {
    summarize_with(entries, since, Some(current))
}

/// What the last check of a stream looked like.
struct Last {
    counts: BTreeMap<(String, String), usize>,
    main: String,
    lists: String,
    skip_markers: usize,
    /// How many `personal_add`s the record held at that check.
    adds: usize,
    /// How many `personal_add`s and `personal_remove`s it held.
    events: usize,
}

pub(crate) fn summarize_with(
    entries: &[Entry],
    since: Option<jiff::civil::Date>,
    current: Option<&Loaded>,
) -> Summary {
    let start = since.map(|d| {
        d.to_zoned(jiff::tz::TimeZone::system())
            .and_then(|z| z.start_of_day())
            .map(|z| z.timestamp())
            .unwrap_or_else(|_| jiff::Timestamp::MIN)
    });
    let in_period = |time: &str| match start {
        None => true,
        Some(s) => time.parse::<jiff::Timestamp>().is_ok_and(|t| t >= s),
    };
    let mut s = Summary {
        since: since.map(|d| d.to_string()),
        checks: 0,
        command_line: 0,
        ai_apps: 0,
        editor: 0,
        personal_rows_added: 0,
        packs: Vec::new(),
        most_overridden: Vec::new(),
        your_rows: Vec::new(),
        never_fired: None,
    };
    let mut rules: BTreeMap<(String, String), Rule> = BTreeMap::new();
    let mut streams: HashMap<String, Last> = HashMap::new();
    // Each stream's latest check in the period.
    let mut left: HashMap<String, BTreeMap<(String, String), usize>> = HashMap::new();
    // The (term, scope) of every personal row added, in file order; the term lowercased.
    let mut adds: Vec<(String, String)> = Vec::new();
    // The (term, scope) of every personal row added or removed, in file order.
    let mut events: Vec<(String, String)> = Vec::new();
    let mut fired_terms: std::collections::HashSet<String> = Default::default();
    for entry in entries {
        match entry {
            Entry::PersonalAdd(a) => {
                adds.push((a.term.to_lowercase(), a.scope.clone()));
                events.push((a.term.to_lowercase(), a.scope.clone()));
                if in_period(&a.time) {
                    s.personal_rows_added += 1;
                }
            }
            Entry::PersonalRemove(r) => events.push((r.term.to_lowercase(), r.scope.clone())),
            Entry::Check(c) => {
                let counted = in_period(&c.time);
                let mut counts: BTreeMap<(String, String), usize> = BTreeMap::new();
                for f in &c.findings {
                    *counts.entry((f.pack.clone(), f.term.clone())).or_default() += f.count;
                }
                if counted {
                    s.checks += 1;
                    match c.via {
                        crate::record::Via::Cli => s.command_line += 1,
                        crate::record::Via::Mcp => s.ai_apps += 1,
                        crate::record::Via::Lsp => s.editor += 1,
                    }
                    for (_, term) in counts.keys() {
                        fired_terms.insert(term.to_ascii_lowercase());
                    }
                }
                let Some(doc) = &c.doc else {
                    if counted {
                        for (key, n) in &counts {
                            rule(&mut rules, key).fired += n;
                        }
                    }
                    continue;
                };
                let key = format!(
                    "{doc}|{}|{}",
                    c.reader.as_deref().unwrap_or(""),
                    c.packs.join(",")
                );
                let prev = streams.get(&key);
                if counted {
                    let empty = BTreeMap::new();
                    let before = prev.map_or(&empty, |p| &p.counts);
                    for (k, &n) in &counts {
                        let was = before.get(k).copied().unwrap_or(0);
                        if n > was {
                            rule(&mut rules, k).fired += n - was;
                        }
                    }
                    if let Some(p) = prev {
                        // A row counts in this stream only when it is for all writing, for
                        // the stream's reader, or for one of the own packs the stream chose.
                        let reader_scope = c.reader.as_ref().map(|r| format!("reader:{r}"));
                        let touches = |rows: &[(String, String)], term: &str| {
                            rows.iter().any(|(t, scope)| {
                                t == term
                                    && (scope == "all"
                                        || Some(scope) == reader_scope.as_ref()
                                        || scope
                                            .strip_prefix("pack:")
                                            .is_some_and(|id| c.packs.iter().any(|p| p == id)))
                            })
                        };
                        let between = &adds[p.adds..];
                        let between_events = &events[p.events..];
                        let more_skips = c.skip_markers > p.skip_markers;
                        for (k, &was) in &p.counts {
                            let now = counts.get(k).copied().unwrap_or(0);
                            if now >= was {
                                continue;
                            }
                            let d = was - now;
                            let r = rule(&mut rules, k);
                            let term = k.1.to_lowercase();
                            let added = k.0 != "personal" && touches(between, &term);
                            if added || more_skips {
                                r.overridden += d;
                            } else if if k.0 == "personal" {
                                // `main` leaves personal rows out: a row removed or changed
                                // is a lists change, never an acceptance.
                                p.lists != c.lists || touches(between_events, &term)
                            } else {
                                p.main != c.main
                            } {
                                r.lists_changed += d;
                            } else {
                                r.accepted += d;
                            }
                        }
                    }
                    left.insert(key.clone(), counts.clone());
                }
                streams.insert(
                    key,
                    Last {
                        counts,
                        main: c.main.clone(),
                        lists: c.lists.clone(),
                        skip_markers: c.skip_markers,
                        adds: adds.len(),
                        events: events.len(),
                    },
                );
            }
        }
    }
    for counts in left.values() {
        for (k, &n) in counts {
            rule(&mut rules, k).left += n;
        }
    }
    s.your_rows = your_rows(entries, &in_period);
    s.packs = group(rules, current);
    let mut over: Vec<Overridden> = s
        .packs
        .iter()
        .filter(|p| p.pack != "personal")
        .flat_map(|p| &p.rules)
        .filter(|r| r.overridden > 0)
        .map(|r| Overridden {
            term: r.term.clone(),
            overridden: r.overridden,
        })
        .collect();
    over.sort_by(|a, b| b.overridden.cmp(&a.overridden).then(a.term.cmp(&b.term)));
    over.truncate(3);
    s.most_overridden = over;
    s.never_fired = current.map(|l| {
        l.terms
            .iter()
            .filter(|t| t.action != silverplate_core::Action::Keep)
            .filter(|t| !fired_terms.contains(&t.term.to_ascii_lowercase()))
            .count()
    });
    s
}

fn rule<'a>(
    rules: &'a mut BTreeMap<(String, String), Rule>,
    key: &(String, String),
) -> &'a mut Rule {
    rules.entry(key.clone()).or_insert_with(|| Rule {
        term: key.1.clone(),
        ..Rule::default()
    })
}

/// The rows added in the period that no later removal took away.
fn your_rows(entries: &[Entry], in_period: &dyn Fn(&str) -> bool) -> Vec<String> {
    use crate::personal::{describe, PersonalKind, PersonalRow, PersonalScope};
    let mut rows = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let Entry::PersonalAdd(a) = e else { continue };
        if !in_period(&a.time) {
            continue;
        }
        let removed = entries[i + 1..].iter().any(|later| {
            matches!(later, Entry::PersonalRemove(r)
                if r.term.eq_ignore_ascii_case(&a.term) && r.scope == a.scope)
        });
        if removed {
            continue;
        }
        let scope = PersonalScope::from_record(&a.scope);
        let row = PersonalRow {
            term: a.term.clone(),
            regex: None,
            kind: match a.kind.as_str() {
                "keep" => PersonalKind::Keep,
                "replace" => PersonalKind::Replace(a.use_words.clone().unwrap_or_default()),
                _ => PersonalKind::Explain,
            },
            scope: scope.clone(),
            source: String::new(),
        };
        let date: String = a.time.chars().take(10).collect();
        rows.push(format!("{} ({scope}, {date})", describe(&row)));
    }
    rows
}

/// The rules by pack: load order first, other packs alphabetically, `personal` last. Rules with
/// nothing to show are dropped; each pack's rules are most fired first.
fn group(rules: BTreeMap<(String, String), Rule>, current: Option<&Loaded>) -> Vec<PackRules> {
    let mut order: Vec<String> = Vec::new();
    if let Some(l) = current {
        for t in l.terms.iter() {
            if let Some(o) = l.origin(&t.term) {
                if !order.iter().any(|x| x == o) {
                    order.push(o.to_string());
                }
            }
        }
    }
    let mut by_pack: BTreeMap<String, Vec<Rule>> = BTreeMap::new();
    for ((pack, _), r) in rules {
        if r != (Rule {
            term: r.term.clone(),
            ..Rule::default()
        }) {
            by_pack.entry(pack).or_default().push(r);
        }
    }
    let rank = |p: &str| match p {
        "personal" => (2, 0),
        _ => order.iter().position(|x| x == p).map_or((1, 0), |i| (0, i)),
    };
    let mut packs: Vec<PackRules> = by_pack
        .into_iter()
        .map(|(pack, mut rules)| {
            rules.sort_by(|a, b| b.fired.cmp(&a.fired).then(a.term.cmp(&b.term)));
            PackRules { pack, rules }
        })
        .collect();
    packs.sort_by(|a, b| (rank(&a.pack), &a.pack).cmp(&(rank(&b.pack), &b.pack)));
    packs
}

/// The columns a terminal shows: Hangul and CJK take two.
fn width(s: &str) -> usize {
    s.chars()
        .map(|c| if matches!(c as u32, 0x1100..=0x11FF | 0x2E80..=0xD7FF | 0xF900..=0xFAFF | 0xFF00..=0xFF60) { 2 } else { 1 })
        .sum()
}

pub(crate) fn text(summary: &Summary) -> String {
    let mut out = String::new();
    let period = summary
        .since
        .as_ref()
        .map_or("whole record".to_string(), |d| format!("since {d}"));
    out.push_str(&format!(
        "checks {} (command line {}, AI apps {}, editor {}) · personal rows added {} · {period}\n",
        summary.checks,
        summary.command_line,
        summary.ai_apps,
        summary.editor,
        summary.personal_rows_added
    ));
    let changed = summary
        .packs
        .iter()
        .flat_map(|p| &p.rules)
        .any(|r| r.lists_changed > 0);
    let mut heads = vec!["fired", "accepted", "overridden"];
    if changed {
        heads.push("lists changed");
    }
    heads.push("left");
    let name_w = summary
        .packs
        .iter()
        .flat_map(|p| p.rules.iter().map(|r| 2 + width(&r.term)))
        .chain([width("pack / rule")])
        .max()
        .unwrap_or(0);
    if !summary.packs.is_empty() {
        out.push('\n');
        let cells = |name: &str, nums: Option<Vec<usize>>| {
            let mut line = format!("{name}{}", " ".repeat(name_w - width(name)));
            for (i, h) in heads.iter().enumerate() {
                let v = nums.as_ref().map_or(h.to_string(), |n| n[i].to_string());
                line.push_str(&format!("  {v:>w$}", w = h.len()));
            }
            line.push('\n');
            line
        };
        out.push_str(&cells("pack / rule", None));
        for p in &summary.packs {
            out.push_str(&format!("{}\n", p.pack));
            for r in &p.rules {
                let mut n = vec![r.fired, r.accepted, r.overridden];
                if changed {
                    n.push(r.lists_changed);
                }
                n.push(r.left);
                out.push_str(&cells(&format!("  {}", r.term), Some(n)));
            }
        }
        out.push('\n');
    }
    if !summary.most_overridden.is_empty() {
        let list: Vec<String> = summary
            .most_overridden
            .iter()
            .map(|o| format!("{} ({})", o.term, o.overridden))
            .collect();
        out.push_str(&format!("most overridden: {}\n", list.join(", ")));
    }
    if !summary.your_rows.is_empty() {
        out.push_str(&format!("your rows: {}\n", summary.your_rows.join(" · ")));
    }
    if let Some(n) = summary.never_fired {
        match &summary.since {
            Some(d) => out.push_str(&format!("rows that never fired since {d}: {n}\n")),
            None => out.push_str(&format!("rows that never fired: {n}\n")),
        }
    }
    out
}

/// What to say when nothing has been recorded yet; `None` once there is a record.
pub(crate) fn no_record(state_dir: &Path) -> Option<String> {
    let record = state_dir.join("record.jsonl");
    (!record.exists()).then(|| {
        format!(
            "no record yet: checks are recorded in {}",
            record.display()
        )
    })
}

/// The line that says how many record lines were skipped.
pub(crate) fn unparsed_message(unparsed: usize) -> String {
    let what = if unparsed == 1 {
        "record line could not be read and was skipped"
    } else {
        "record lines could not be read and were skipped"
    };
    format!("{unparsed} {what}")
}

pub(crate) fn run(
    args: &RecordArgs,
    config_dir: &Path,
    state_dir: &Path,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    if let Some(message) = no_record(state_dir) {
        let _ = writeln!(stdout, "{message}");
        return 0;
    }
    let (entries, unparsed) = match crate::record::read_all(state_dir) {
        Ok(r) => r,
        Err(e) => {
            let _ = writeln!(stderr, "silverplate: record: {e}");
            return 1;
        }
    };
    if unparsed > 0 {
        let _ = writeln!(stderr, "{}", unparsed_message(unparsed));
    }
    let personal_dir: PathBuf = config_dir.join("personal");
    // The lists the checks read: in team mode, the packs copy, as `record_summary` does.
    let loaded = crate::remote::load(crate::lists::ListOptions {
        config_dir: config_dir.to_path_buf(),
        project_dir: None,
        default_packs: true,
        extra_terms: vec![],
        reader: None,
        packs: vec![],
        language: None,
        personal_dir: Some(personal_dir),
    });
    let current = match loaded {
        Ok(l) => Some(l),
        Err(e) => {
            let _ = writeln!(
                stderr,
                "silverplate: record: the lists could not be loaded: {e}"
            );
            None
        }
    };
    let summary = summarize_with(&entries, args.since, current.as_ref());
    if args.json {
        let json = serde_json::to_string_pretty(&summary).unwrap_or_default();
        let _ = writeln!(stdout, "{json}");
    } else {
        let _ = write!(stdout, "{}", text(&summary));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{CheckEntry, FindingCount, PersonalAddEntry, Via};

    const T1: &str = "2026-12-01T12:00:00+09:00";
    const T2: &str = "2026-12-03T12:00:00+09:00";

    fn check(
        time: &str,
        doc: Option<&str>,
        main: &str,
        skips: usize,
        f: &[(&str, &str, usize)],
    ) -> Entry {
        Entry::Check(CheckEntry {
            v: 1,
            time: time.into(),
            via: Via::Cli,
            doc: doc.map(String::from),
            content: "c".into(),
            lists: main.into(),
            main: main.into(),
            reader: None,
            packs: vec![],
            language: None,
            skip_markers: skips,
            findings: f
                .iter()
                .map(|(pack, term, count)| FindingCount {
                    pack: pack.to_string(),
                    term: term.to_string(),
                    kind: "replace".into(),
                    count: *count,
                })
                .collect(),
            model: None,
            chars: None,
        })
    }

    fn with_reader(e: Entry, reader: &str) -> Entry {
        let Entry::Check(mut c) = e else {
            unreachable!()
        };
        c.reader = Some(reader.into());
        Entry::Check(c)
    }

    fn add(time: &str, term: &str) -> Entry {
        Entry::PersonalAdd(PersonalAddEntry {
            v: 1,
            time: time.into(),
            term: term.into(),
            kind: "replace".into(),
            use_words: Some("측정하다".into()),
            scope: "all".into(),
            doc: None,
            sentence: None,
        })
    }

    fn rule_of<'a>(s: &'a Summary, pack: &str, term: &str) -> &'a Rule {
        s.packs
            .iter()
            .find(|p| p.pack == pack)
            .and_then(|p| p.rules.iter().find(|r| r.term == term))
            .unwrap_or_else(|| panic!("no rule {pack}/{term} in {:?}", s.packs))
    }

    fn numbers(r: &Rule) -> [usize; 5] {
        [r.fired, r.accepted, r.overridden, r.lists_changed, r.left]
    }

    #[test]
    fn fired_then_accepted() {
        let e = [
            check(T1, Some("a"), "m", 0, &[("p", "재다", 2)]),
            check(T1, Some("a"), "m", 0, &[]),
        ];
        let s = summarize_with(&e, None, None);
        assert_eq!(numbers(rule_of(&s, "p", "재다")), [2, 2, 0, 0, 0]);
    }

    #[test]
    fn lists_changed_is_not_accepted() {
        let e = [
            check(T1, Some("a"), "m1", 0, &[("p", "재다", 2)]),
            check(T1, Some("a"), "m2", 0, &[]),
        ];
        let s = summarize_with(&e, None, None);
        assert_eq!(numbers(rule_of(&s, "p", "재다")), [2, 0, 0, 2, 0]);
    }

    #[test]
    fn a_personal_replace_is_an_override_of_the_main_row() {
        let e = [
            check(T1, Some("a"), "m", 0, &[("formal-register", "재다", 2)]),
            add(T1, "재다"),
            check(T1, Some("a"), "m", 0, &[("personal", "재다", 2)]),
        ];
        let s = summarize_with(&e, None, None);
        assert_eq!(
            numbers(rule_of(&s, "formal-register", "재다")),
            [2, 0, 2, 0, 0]
        );
        assert_eq!(numbers(rule_of(&s, "personal", "재다")), [2, 0, 0, 0, 2]);
        assert_eq!(
            s.most_overridden,
            [Overridden {
                term: "재다".into(),
                overridden: 2
            }]
        );
        assert_eq!(s.personal_rows_added, 1);
        assert_eq!(s.your_rows, ["재다 → 측정하다 (all writing, 2026-12-01)"]);
    }

    #[test]
    fn a_new_skip_marker_is_an_override() {
        let e = [
            check(T1, Some("a"), "m", 0, &[("p", "재다", 1)]),
            check(T1, Some("a"), "m", 1, &[]),
        ];
        let s = summarize_with(&e, None, None);
        assert_eq!(numbers(rule_of(&s, "p", "재다")), [1, 0, 1, 0, 0]);
    }

    #[test]
    fn streams_do_not_mix() {
        let e = [
            check(T1, Some("a"), "m", 0, &[("p", "재다", 2)]),
            with_reader(check(T1, Some("a"), "m", 0, &[("p", "재다", 2)]), "r"),
            check(T1, Some("a"), "m", 0, &[("p", "재다", 2)]),
        ];
        let s = summarize_with(&e, None, None);
        // Two streams, each fired its own 2; nothing new fired when switching back.
        assert_eq!(numbers(rule_of(&s, "p", "재다")), [4, 0, 0, 0, 4]);
    }

    #[test]
    fn unnamed_text_fires_but_is_never_left() {
        let e = [check(T1, None, "m", 0, &[("p", "재다", 3)])];
        let s = summarize_with(&e, None, None);
        assert_eq!(numbers(rule_of(&s, "p", "재다")), [3, 0, 0, 0, 0]);
        assert_eq!(s.checks, 1);
    }

    #[test]
    fn since_counts_only_checks_in_the_period_but_compares_with_the_one_before() {
        let e = [
            check(T1, Some("a"), "m", 0, &[("p", "재다", 2)]),
            check(T2, Some("a"), "m", 0, &[("p", "재다", 1)]),
        ];
        let since = "2026-12-02".parse().unwrap();
        let s = summarize_with(&e, Some(since), None);
        assert_eq!(s.checks, 1);
        assert_eq!(s.since.as_deref(), Some("2026-12-02"));
        assert_eq!(numbers(rule_of(&s, "p", "재다")), [0, 1, 0, 0, 1]);
        let whole = summarize_with(&e, None, None);
        assert_eq!(numbers(rule_of(&whole, "p", "재다")), [2, 1, 0, 0, 1]);
    }

    #[test]
    fn a_removed_row_is_not_listed() {
        let mut e = vec![add(T1, "재다")];
        e.push(Entry::PersonalRemove(crate::record::PersonalRemoveEntry {
            v: 1,
            time: T2.into(),
            term: "재다".into(),
            scope: "all".into(),
        }));
        let s = summarize_with(&e, None, None);
        assert_eq!((s.personal_rows_added, s.your_rows.len()), (1, 0));
    }

    #[test]
    fn text_has_a_lists_changed_column_only_when_needed() {
        let e = [
            check(T1, Some("a"), "m", 0, &[("p", "재다", 2)]),
            check(T1, Some("a"), "m", 0, &[]),
        ];
        let t = text(&summarize_with(&e, None, None));
        assert!(t.starts_with("checks 2 (command line 2, AI apps 0, editor 0) · personal rows added 0 · whole record\n"), "{t}");
        assert!(!t.contains("lists changed"), "{t}");
        let e = [
            check(T1, Some("a"), "m1", 0, &[("p", "재다", 2)]),
            check(T1, Some("a"), "m2", 0, &[]),
        ];
        let t = text(&summarize_with(&e, None, None));
        assert!(t.contains("lists changed"), "{t}");
    }

    #[test]
    fn packs_follow_load_order_personal_last_and_never_fired_counts_unfired_rows() {
        use crate::lists::{self, ListOptions};
        let t = tempfile::TempDir::new().unwrap();
        let cfg = t.path();
        let write = |rel: &str, text: &str| {
            let p = cfg.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        write(
            "config.toml",
            "default_packs = [\"packs/zeta\", \"packs/alpha\"]\n",
        );
        for (id, term) in [("zeta", "가나"), ("alpha", "다라")] {
            write(
                &format!("packs/{id}/pack.toml"),
                &format!("name = \"{id}\"\nlists = [\"terms.csv\"]\n"),
            );
            write(
                &format!("packs/{id}/terms.csv"),
                &format!("term,regex,gloss,action\n{term},,x,replace\n마바,,,keep\n"),
            );
        }
        write(
            "personal/terms.csv",
            "term,regex,gloss,action,source\n사아,,y,replace,Ann 2026-12-02\n",
        );
        let l = lists::load(&ListOptions {
            config_dir: cfg.to_path_buf(),
            project_dir: None,
            default_packs: true,
            extra_terms: vec![],
            reader: None,
            packs: vec![],
            language: None,
            personal_dir: Some(cfg.join("personal")),
        })
        .unwrap();
        let e = [check(
            T1,
            Some("a"),
            "m",
            0,
            &[
                ("personal", "사아", 1),
                ("alpha", "다라", 1),
                ("zeta", "가나", 1),
                ("zzz", "x", 1),
            ],
        )];
        let s = summarize(&e, None, &l);
        let order: Vec<&str> = s.packs.iter().map(|p| p.pack.as_str()).collect();
        assert_eq!(order, ["zeta", "alpha", "zzz", "personal"]);
        assert_eq!(s.never_fired, Some(0));
        let s = summarize(
            &[check(T1, Some("a"), "m", 0, &[("alpha", "다라", 1)])],
            None,
            &l,
        );
        assert_eq!(s.never_fired, Some(2));
        assert!(text(&s).contains("rows that never fired: 2\n"));
        let s = summarize(&[], Some("2026-12-02".parse().unwrap()), &l);
        assert!(
            text(&s).contains("rows that never fired since 2026-12-02: 3\n"),
            "{}",
            text(&s)
        );
    }

    fn with_lists(e: Entry, lists: &str) -> Entry {
        let Entry::Check(mut c) = e else {
            unreachable!()
        };
        c.lists = lists.into();
        Entry::Check(c)
    }

    fn remove(time: &str, term: &str) -> Entry {
        Entry::PersonalRemove(crate::record::PersonalRemoveEntry {
            v: 1,
            time: time.into(),
            term: term.into(),
            scope: "all".into(),
        })
    }

    #[test]
    fn removing_a_personal_row_is_not_an_acceptance() {
        let e = [
            add(T1, "재다"),
            with_lists(
                check(T1, Some("a"), "m", 0, &[("personal", "재다", 2)]),
                "l1",
            ),
            remove(T1, "재다"),
            with_lists(check(T1, Some("a"), "m", 0, &[("p", "재다", 2)]), "l2"),
        ];
        let s = summarize_with(&e, None, None);
        assert_eq!(numbers(rule_of(&s, "personal", "재다")), [2, 0, 0, 2, 0]);
        assert_eq!(numbers(rule_of(&s, "p", "재다")), [2, 0, 0, 0, 2]);
    }

    #[test]
    fn a_personal_finding_that_goes_with_a_lists_change_is_lists_changed() {
        let e = [
            with_lists(
                check(T1, Some("a"), "m", 0, &[("personal", "재다", 2)]),
                "l1",
            ),
            with_lists(check(T1, Some("a"), "m", 0, &[]), "l2"),
        ];
        let s = summarize_with(&e, None, None);
        assert_eq!(numbers(rule_of(&s, "personal", "재다")), [2, 0, 0, 2, 0]);
    }

    /// `e`, a row added or removed, with its scope set to `scope`.
    fn scoped(e: Entry, scope: &str) -> Entry {
        match e {
            Entry::PersonalAdd(mut a) => {
                a.scope = scope.into();
                Entry::PersonalAdd(a)
            }
            Entry::PersonalRemove(mut r) => {
                r.scope = scope.into();
                Entry::PersonalRemove(r)
            }
            other => other,
        }
    }

    #[test]
    fn a_reader_row_overrides_only_that_readers_stream() {
        let e = [
            with_reader(check(T1, Some("a"), "m", 0, &[("p", "FEA", 1)]), "pe"),
            check(T1, Some("a"), "m", 0, &[("p", "FEA", 1)]),
            scoped(add(T1, "FEA"), "reader:pe"),
            with_reader(check(T1, Some("a"), "m", 0, &[]), "pe"),
            // A genuine fix in the stream with no reader: the row is not for it.
            check(T1, Some("a"), "m", 0, &[]),
        ];
        let s = summarize_with(&e, None, None);
        assert_eq!(numbers(rule_of(&s, "p", "FEA")), [2, 1, 1, 0, 0]);
        assert_eq!(
            s.most_overridden,
            [Overridden {
                term: "FEA".into(),
                overridden: 1
            }]
        );
        // A row for all writing overrides in every stream.
        let mut all = e.clone();
        all[2] = scoped(add(T1, "FEA"), "all");
        let s = summarize_with(&all, None, None);
        assert_eq!(numbers(rule_of(&s, "p", "FEA")), [2, 0, 2, 0, 0]);
        // A row for another reader overrides in neither.
        let mut other = e.clone();
        other[2] = scoped(add(T1, "FEA"), "reader:cio");
        let s = summarize_with(&other, None, None);
        assert_eq!(numbers(rule_of(&s, "p", "FEA")), [2, 2, 0, 0, 0]);
    }

    fn with_packs(e: Entry, packs: &[&str]) -> Entry {
        let Entry::Check(mut c) = e else {
            unreachable!()
        };
        c.packs = packs.iter().map(|p| p.to_string()).collect();
        Entry::Check(c)
    }

    #[test]
    fn a_row_added_to_a_chosen_own_pack_counts_as_an_override() {
        let stream = |packs: &[&str]| {
            [
                with_packs(check(T1, Some("a"), "m", 0, &[("p", "FEA", 2)]), packs),
                scoped(add(T1, "FEA"), "pack:blog"),
                with_packs(check(T1, Some("a"), "m", 0, &[]), packs),
            ]
        };
        let s = summarize_with(&stream(&["public", "blog"]), None, None);
        assert_eq!(numbers(rule_of(&s, "p", "FEA")), [2, 0, 2, 0, 0]);
        // With the pack not chosen the row is not in effect: the drop is the writer's.
        let s = summarize_with(&stream(&[]), None, None);
        assert_eq!(numbers(rule_of(&s, "p", "FEA")), [2, 2, 0, 0, 0]);
        let s = summarize_with(&stream(&["blog2"]), None, None);
        assert_eq!(numbers(rule_of(&s, "p", "FEA")), [2, 2, 0, 0, 0]);
    }

    #[test]
    fn your_rows_name_the_pack() {
        let Entry::PersonalAdd(mut a) = scoped(add(T1, "FEA"), "pack:blog") else {
            unreachable!()
        };
        a.kind = "keep".into();
        a.use_words = None;
        let s = summarize_with(&[Entry::PersonalAdd(a)], None, None);
        assert_eq!(s.your_rows, ["keep FEA (pack blog, 2026-12-01)"]);
    }

    #[test]
    fn an_add_before_the_earlier_check_of_a_pair_does_not_count() {
        let e = [
            add(T1, "재다"),
            check(T1, Some("a"), "m", 0, &[("p", "재다", 2)]),
            check(T1, Some("a"), "m", 0, &[]),
        ];
        let s = summarize_with(&e, None, None);
        assert_eq!(numbers(rule_of(&s, "p", "재다")), [2, 2, 0, 0, 0]);
    }

    #[test]
    fn removing_another_readers_row_does_not_change_a_personal_finding() {
        let e = [
            with_lists(
                check(T1, Some("a"), "m", 0, &[("personal", "재다", 2)]),
                "l1",
            ),
            scoped(remove(T1, "재다"), "reader:pe"),
            with_lists(check(T1, Some("a"), "m", 0, &[]), "l1"),
        ];
        let s = summarize_with(&e, None, None);
        assert_eq!(numbers(rule_of(&s, "personal", "재다")), [2, 2, 0, 0, 0]);
    }

    #[test]
    fn a_personal_finding_that_goes_with_the_same_lists_is_accepted() {
        let e = [
            with_lists(
                check(T1, Some("a"), "m", 0, &[("personal", "재다", 2)]),
                "l1",
            ),
            with_lists(check(T1, Some("a"), "m", 0, &[]), "l1"),
        ];
        let s = summarize_with(&e, None, None);
        assert_eq!(numbers(rule_of(&s, "personal", "재다")), [2, 2, 0, 0, 0]);
    }
}
