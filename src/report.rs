//! The numbers of a personal report: drafts by model and the two headline numbers.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::lists::PublicPack;
use crate::record::{stream_key, CheckEntry, Entry, Via};

/// A model row shows its two headline numbers from this many drafts.
const MIN_DRAFTS: usize = 3;

/// One model's drafts in one language group.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct ModelRow {
    pub model: String,
    pub drafts: usize,
    /// Σ first-check `chars` of the drafts that have it.
    pub chars: usize,
    /// Σ first-check findings of all the drafts.
    pub first_findings: usize,
    pub per_1k: Option<f64>,
    /// Drafts with at least two checks in the period, both with the same lists.
    pub fixed_drafts: usize,
    pub fixed: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct LanguageGroup {
    pub language: String,
    pub models: Vec<ModelRow>,
    /// Drafts whose first check has no `chars`.
    pub no_length: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct PackRow {
    pub pack: String,
    pub fired: usize,
    pub accepted: usize,
    pub overridden: usize,
    pub left: usize,
    /// At most 5, most fired first; always empty for `personal`.
    pub top_terms: Vec<(String, usize)>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct PackVersion {
    pub pack: String,
    /// `None`: not found at report time.
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Report {
    pub since: String,
    pub until: String,
    pub groups: Vec<LanguageGroup>,
    pub packs: Vec<PackRow>,
    pub personal: Option<PackRow>,
    pub personal_packs: usize,
    pub packs_used: Vec<PackVersion>,
}

/// The first 12 hex digits of the SHA-256 over the bytes of the pack's list files, in the order
/// its `pack.toml` names them; `None` when one cannot be read.
fn pack_version(pack: &PublicPack) -> Option<String> {
    let mut hasher = Sha256::new();
    for list in &pack.lists {
        hasher.update(std::fs::read(pack.dir.join(list)).ok()?);
    }
    let mut hex = format!("{:x}", hasher.finalize());
    hex.truncate(12);
    Some(hex)
}

fn start_of(d: Option<jiff::civil::Date>) -> jiff::Timestamp {
    d.and_then(|d| {
        d.to_zoned(jiff::tz::TimeZone::system())
            .and_then(|z| z.start_of_day())
            .map(|z| z.timestamp())
            .ok()
    })
    .unwrap_or(jiff::Timestamp::MAX)
}

fn findings(c: &CheckEntry) -> usize {
    c.findings.iter().map(|f| f.count).sum()
}

/// One draft: its first-ever check, its last check in the period and how many there were.
struct Draft<'a> {
    first: &'a CheckEntry,
    first_counted: bool,
    last: &'a CheckEntry,
    checks: usize,
}

#[derive(Default)]
struct Acc {
    drafts: usize,
    chars: usize,
    first_findings: usize,
    /// Drafts whose first check has `chars`.
    measured: usize,
    /// First-check findings of the drafts that have `chars`.
    measured_findings: usize,
    fixed_drafts: usize,
    fixed_first: usize,
    fixed_last: usize,
}

/// A language group's name, its model rows and its no-length count while counting.
type Group<'a> = (&'a str, BTreeMap<(u8, String), Acc>, usize);

pub(crate) fn build(
    entries: &[Entry],
    since: jiff::civil::Date,
    until: jiff::civil::Date,
    public: &[PublicPack],
) -> Report {
    let start = start_of(Some(since));
    let end = start_of(until.tomorrow().ok());
    let in_period = |time: &str| {
        time.parse::<jiff::Timestamp>()
            .is_ok_and(|t| t >= start && t < end)
    };

    let mut streams: HashMap<String, Draft> = HashMap::new();
    let mut unnamed: Vec<&CheckEntry> = Vec::new();
    let mut chosen: std::collections::HashSet<&str> = Default::default();
    for entry in entries {
        let Entry::Check(c) = entry else { continue };
        let counted = in_period(&c.time);
        if counted {
            chosen.extend(c.packs.iter().map(String::as_str));
        }
        match stream_key(c) {
            None => {
                if counted {
                    unnamed.push(c);
                }
            }
            Some(key) => match streams.get_mut(&key) {
                None => {
                    streams.insert(
                        key,
                        Draft { first: c, first_counted: counted, last: c, checks: counted as usize },
                    );
                }
                Some(d) => {
                    if counted {
                        d.last = c;
                        d.checks += 1;
                    }
                }
            },
        }
    }

    // language group -> (model rank, model) -> numbers; and the no-length count per group.
    let mut groups: BTreeMap<u8, Group> = BTreeMap::new();
    let drafts = streams
        .values()
        .filter(|d| d.first_counted)
        .map(|d| (d.first, d.last, d.checks))
        .chain(unnamed.iter().map(|c| (*c, *c, 1)));
    for (first, last, checks) in drafts {
        let (rank, name) = match first.language.as_deref() {
            Some("ko") => (0, "ko"),
            Some("en") => (1, "en"),
            _ => (2, "ko+en"),
        };
        let model = match (&first.model, first.via) {
            // The labels `editor` and `unknown` are ours: a model with such a name is unknown.
            (Some(m), _) if m != "editor" && m != "unknown" => (0, m.clone()),
            (Some(_), _) => (2, "unknown".to_string()),
            (None, Via::Lsp) => (1, "editor".to_string()),
            (None, _) => (2, "unknown".to_string()),
        };
        let group = groups.entry(rank).or_insert_with(|| (name, BTreeMap::new(), 0));
        let acc = group.1.entry(model).or_default();
        acc.drafts += 1;
        let n = findings(first);
        acc.first_findings += n;
        match first.chars {
            Some(chars) => {
                acc.chars += chars;
                acc.measured += 1;
                acc.measured_findings += n;
            }
            None => group.2 += 1,
        }
        // Fixed by the writer: the same lists at both checks. An update or a new
        // personal row between them changes the count without a change to the text.
        if checks >= 2 && first.lists == last.lists {
            acc.fixed_drafts += 1;
            acc.fixed_first += n;
            acc.fixed_last += findings(last);
        }
    }
    let groups = groups
        .into_values()
        .map(|(language, models, no_length)| LanguageGroup {
            language: language.to_string(),
            models: models
                .into_iter()
                .map(|((rank, model), a)| {
                    let headline = rank != 2 && a.drafts >= MIN_DRAFTS;
                    ModelRow {
                        model,
                        drafts: a.drafts,
                        chars: a.chars,
                        first_findings: a.first_findings,
                        per_1k: (headline && a.measured >= MIN_DRAFTS && a.chars > 0)
                            .then(|| a.measured_findings as f64 / a.chars as f64 * 1000.0),
                        fixed_drafts: a.fixed_drafts,
                        fixed: (headline && a.fixed_first > 0)
                            .then(|| 1.0 - a.fixed_last as f64 / a.fixed_first as f64),
                    }
                })
                .collect(),
            no_length,
        })
        .collect();

    // The packs: what fired up to the end of `until`, public ones by id, the rest as personal.
    let upto: Vec<Entry> = entries
        .iter()
        .filter(|e| {
            let time = match e {
                Entry::Check(c) => &c.time,
                Entry::PersonalAdd(a) => &a.time,
                Entry::PersonalRemove(r) => &r.time,
            };
            time.parse::<jiff::Timestamp>().map_or(true, |t| t < end)
        })
        .cloned()
        .collect();
    let summary = crate::summary::summarize_with(&upto, Some(since), None);
    let mut packs = Vec::new();
    let mut personal: Option<PackRow> = None;
    let mut personal_packs = 0;
    for p in &summary.packs {
        let mut row = PackRow {
            pack: p.pack.clone(),
            fired: p.rules.iter().map(|r| r.fired).sum(),
            accepted: p.rules.iter().map(|r| r.accepted).sum(),
            overridden: p.rules.iter().map(|r| r.overridden).sum(),
            left: p.rules.iter().map(|r| r.left).sum(),
            top_terms: Vec::new(),
        };
        if public.iter().any(|q| q.id == p.pack) {
            let mut terms: Vec<(String, usize)> = p
                .rules
                .iter()
                .filter(|r| r.fired > 0)
                .map(|r| (r.term.clone(), r.fired))
                .collect();
            terms.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            terms.truncate(5);
            row.top_terms = terms;
            packs.push(row);
        } else {
            personal_packs += 1;
            let sum = personal.get_or_insert_with(|| PackRow {
                pack: "personal".to_string(),
                fired: 0,
                accepted: 0,
                overridden: 0,
                left: 0,
                top_terms: Vec::new(),
            });
            sum.fired += row.fired;
            sum.accepted += row.accepted;
            sum.overridden += row.overridden;
            sum.left += row.left;
        }
    }

    let packs_used = public
        .iter()
        .filter(|p| p.default || chosen.contains(p.id.as_str()))
        .map(|p| PackVersion { pack: p.id.clone(), version: pack_version(p) })
        .collect();

    Report {
        since: since.to_string(),
        until: until.to_string(),
        groups,
        packs,
        personal,
        personal_packs,
        packs_used,
    }
}

fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// A name safe inside a Markdown table cell: `|`, line breaks and other control characters
/// become a space. The JSON keeps the name as it is.
fn cell(name: &str) -> String {
    name.chars().map(|c| if c == '|' || c.is_control() { ' ' } else { c }).collect()
}

/// The report as Markdown, from the numbers alone.
pub(crate) fn markdown(r: &Report) -> String {
    let mut out = String::new();
    out.push_str(&format!("# silverplate report · {} – {}\n\n", r.since, r.until));
    for g in &r.groups {
        out.push_str(&format!("## {}\n\n", g.language));
        out.push_str("| model | drafts | chars | findings/1k chars (first check) | fixed by last check |\n");
        out.push_str("|---|---|---|---|---|\n");
        for m in &g.models {
            let per_1k = m.per_1k.map_or("–".to_string(), |v| format!("{v:.1}"));
            let fixed = match m.fixed {
                Some(v) => format!("{:.0}% (of {} drafts)", v * 100.0, m.fixed_drafts),
                None => "–".to_string(),
            };
            let chars = if m.chars > 0 { thousands(m.chars) } else { "–".to_string() };
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                cell(&m.model), m.drafts, chars, per_1k, fixed
            ));
        }
        if g.no_length > 0 {
            out.push_str(&format!("\nNo length recorded: {} drafts\n", g.no_length));
        }
        out.push('\n');
    }
    if r.groups.is_empty() {
        out.push_str("No drafts in this period.\n\n");
    }
    if !r.packs.is_empty() || r.personal.is_some() {
        out.push_str("| by pack | fired | accepted | overridden | left |\n|---|---|---|---|---|\n");
        for p in &r.packs {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                cell(&p.pack), p.fired, p.accepted, p.overridden, p.left
            ));
        }
        if let Some(p) = &r.personal {
            out.push_str(&format!(
                "| personal ({} packs) | {} | {} | {} | {} |\n",
                r.personal_packs, p.fired, p.accepted, p.overridden, p.left
            ));
        }
        out.push('\n');
        for p in r.packs.iter().filter(|p| !p.top_terms.is_empty()) {
            let terms: Vec<String> =
                p.top_terms.iter().map(|(t, n)| format!("{t} ({n})")).collect();
            out.push_str(&format!("top terms, {}: {}\n", cell(&p.pack), terms.join(", ")));
        }
        if r.packs.iter().any(|p| !p.top_terms.is_empty()) {
            out.push('\n');
        }
    }
    if !r.packs_used.is_empty() {
        let used: Vec<String> = r
            .packs_used
            .iter()
            .map(|p| match &p.version {
                Some(v) => format!("{}@{}", cell(&p.pack), v),
                None => format!("{}@not found at report time", cell(&p.pack)),
            })
            .collect();
        out.push_str(&format!("packs used: {}\n\n", used.join(" · ")));
    }
    out.push_str("Model names are given by the AI and not checked.\n");
    out.push_str("Drafts differ between models; compare with the counts in mind.\n");
    out
}

#[derive(clap::Args)]
pub struct ReportArgs {
    /// First day of the period, YYYY-MM-DD (your local midnight).
    #[arg(long, value_name = "DATE", value_parser = crate::summary::parse_date)]
    since: jiff::civil::Date,

    /// Last day of the period, included; today by default.
    #[arg(long, value_name = "DATE", value_parser = crate::summary::parse_date)]
    until: Option<jiff::civil::Date>,

    /// Write the files in this folder (the current folder by default).
    #[arg(long, value_name = "DIR")]
    out: Option<std::path::PathBuf>,

    /// Name the public packs of this lists folder, as the Claude Desktop
    /// extension uses, instead of those of your own configuration.
    #[arg(long, value_name = "DIR")]
    lists_dir: Option<std::path::PathBuf>,
}

pub(crate) fn run(
    args: &ReportArgs,
    config_dir: &std::path::Path,
    state_dir: &std::path::Path,
    stdout: &mut dyn std::io::Write,
    stderr: &mut dyn std::io::Write,
) -> i32 {
    // A missing record is a report of zero drafts, not an error.
    let entries = if crate::summary::no_record(state_dir).is_some() {
        Vec::new()
    } else {
        match crate::record::read_all(state_dir) {
            Ok((entries, unparsed)) => {
                if unparsed > 0 {
                    let _ = writeln!(stderr, "{}", crate::summary::unparsed_message(unparsed));
                }
                entries
            }
            Err(e) => {
                let _ = writeln!(stderr, "silverplate: report: {e}");
                return 1;
            }
        }
    };
    let until = args.until.unwrap_or_else(|| jiff::Zoned::now().date());
    if args.since > until {
        let _ = writeln!(stderr, "silverplate: report: --since is after --until");
        return 2;
    }
    let mut public = match &args.lists_dir {
        Some(dir) => crate::lists::public_packs(dir),
        None => crate::remote::public_packs_for_current(config_dir),
    };
    // A pack of the user's own is never named, even when a public pack has its id.
    if let Ok(own) = crate::lists::own_packs(&config_dir.join("personal").join("packs")) {
        public.retain(|p| !own.iter().any(|o| o.id == p.id));
    }
    let report = build(&entries, args.since, until, &public);
    let dir = args.out.clone().unwrap_or_else(|| std::path::PathBuf::from("."));
    let base = format!("silverplate-report-{}-{}", report.since, report.until);
    let md = dir.join(format!("{base}.md"));
    let json = dir.join(format!("{base}.json"));
    let written = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&md, markdown(&report)))
        .and_then(|()| {
            std::fs::write(&json, serde_json::to_string_pretty(&report).unwrap_or_default())
        });
    if let Err(e) = written {
        let _ = writeln!(stderr, "silverplate: report: {}: {e}", dir.display());
        return 1;
    }
    let _ = writeln!(stdout, "{}", md.display());
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lists::PublicPack;
    use crate::record::{CheckEntry, Entry, FindingCount, Via};
    use jiff::civil::{date, Date};
    use std::fs;
    use tempfile::TempDir;

    /// A timestamp at local civil time, so the tests hold in any zone.
    fn at(d: Date, h: i8, m: i8) -> String {
        d.at(h, m, 0, 0)
            .to_zoned(jiff::tz::TimeZone::system())
            .unwrap()
            .timestamp()
            .to_string()
    }

    struct C {
        time: String,
        doc: Option<&'static str>,
        via: Via,
        model: Option<&'static str>,
        chars: Option<usize>,
        language: Option<&'static str>,
        findings: Vec<(&'static str, usize)>,
        packs: Vec<String>,
        lists: &'static str,
    }

    fn c(time: String, doc: Option<&'static str>, findings: usize) -> C {
        C {
            time,
            doc,
            via: Via::Cli,
            model: None,
            chars: Some(1000),
            language: None,
            findings: vec![("core", findings)],
            packs: vec![],
            lists: "l",
        }
    }

    impl C {
        fn model(mut self, m: &'static str) -> C {
            self.model = Some(m);
            self
        }
        fn via(mut self, v: Via) -> C {
            self.via = v;
            self
        }
        fn chars(mut self, n: Option<usize>) -> C {
            self.chars = n;
            self
        }
        fn lang(mut self, l: &'static str) -> C {
            self.language = Some(l);
            self
        }
        fn lists(mut self, l: &'static str) -> C {
            self.lists = l;
            self
        }
        fn found(mut self, f: &[(&'static str, usize)]) -> C {
            self.findings = f.to_vec();
            self
        }
        fn entry(self) -> Entry {
            Entry::Check(CheckEntry {
                v: 1,
                time: self.time,
                via: self.via,
                doc: self.doc.map(String::from),
                content: "c".into(),
                lists: self.lists.into(),
                main: self.lists.into(),
                reader: None,
                packs: self.packs,
                language: self.language.map(String::from),
                skip_markers: 0,
                findings: self
                    .findings
                    .iter()
                    .map(|(pack, count)| FindingCount {
                        pack: pack.to_string(),
                        term: "t".into(),
                        kind: "replace".into(),
                        count: *count,
                    })
                    .collect(),
                model: self.model.map(String::from),
                chars: self.chars,
            })
        }
    }

    const D1: Date = date(2026, 12, 1);
    const D2: Date = date(2026, 12, 3);

    fn core() -> Vec<PublicPack> {
        vec![PublicPack {
            id: "core".into(),
            default: true,
            dir: "nowhere".into(),
            lists: vec!["terms.csv".into()],
        }]
    }

    fn run(entries: &[Entry]) -> Report {
        build(entries, D1, D2, &core())
    }

    fn row<'a>(r: &'a Report, group: &str, model: &str) -> Option<&'a ModelRow> {
        r.groups
            .iter()
            .find(|g| g.language == group)?
            .models
            .iter()
            .find(|m| m.model == model)
    }

    /// Three `m1` drafts: first findings 2/1/3, last 0/0/1, 1000 chars each.
    fn three(first: [usize; 3], last: [usize; 3]) -> Vec<Entry> {
        let docs = ["a", "b", "c"];
        let mut v = vec![];
        for i in 0..3 {
            v.push(c(at(D1, 9, i as i8), Some(docs[i]), first[i]).model("m1").entry());
            v.push(c(at(D1, 10, i as i8), Some(docs[i]), last[i]).via(Via::Lsp).entry());
        }
        v
    }

    #[test]
    fn a_draft_belongs_to_its_first_checks_model() {
        let r = run(&[
            c(at(D1, 9, 0), Some("a"), 4).model("m1").entry(),
            c(at(D1, 10, 0), Some("a"), 0).via(Via::Lsp).entry(),
        ]);
        let m = row(&r, "ko+en", "m1").unwrap();
        assert_eq!(m.drafts, 1);
        assert_eq!(m.first_findings, 4);
        assert_eq!(m.fixed_drafts, 1);
        assert!(row(&r, "ko+en", "editor").is_none());
    }

    #[test]
    fn per_1k_and_fixed_over_three_drafts() {
        let r = run(&three([2, 1, 3], [0, 0, 1]));
        let m = row(&r, "ko+en", "m1").unwrap();
        assert_eq!(m.drafts, 3);
        assert_eq!(m.chars, 3000);
        assert_eq!(m.per_1k, Some(2.0));
        assert_eq!(m.fixed_drafts, 3);
        assert_eq!(m.fixed, Some(1.0 - 1.0 / 6.0));
    }

    #[test]
    fn a_draft_whose_lists_changed_is_not_counted_as_fixed() {
        let mut v = three([2, 1, 3], [0, 0, 1]);
        // Draft "c": the last check ran with other lists (an update, or a new personal row).
        v[5] = c(at(D1, 10, 2), Some("c"), 1).via(Via::Lsp).lists("l2").entry();
        let r = run(&v);
        let m = row(&r, "ko+en", "m1").unwrap();
        assert_eq!(m.drafts, 3);
        assert_eq!(m.fixed_drafts, 2);
        assert_eq!(m.fixed, Some(1.0));
    }

    #[test]
    fn fewer_than_three_drafts_hide_the_headline_numbers() {
        let r = run(&three([2, 1, 3], [0, 0, 1])[..4]);
        let m = row(&r, "ko+en", "m1").unwrap();
        assert_eq!(m.drafts, 2);
        assert_eq!(m.first_findings, 3);
        assert_eq!(m.chars, 2000);
        assert_eq!(m.fixed_drafts, 2);
        assert_eq!(m.per_1k, None);
        assert_eq!(m.fixed, None);
    }

    #[test]
    fn unknown_and_editor_rows() {
        let mut v = vec![];
        for (i, d) in ["a", "b", "c"].into_iter().enumerate() {
            v.push(c(at(D1, 9, i as i8), Some(d), 1).entry());
            v.push(c(at(D1, 11, i as i8), Some(d), 0).entry());
            v.push(c(at(D1, 12, i as i8), Some(&*format!("e{d}").leak()), 1).via(Via::Lsp).entry());
        }
        v.push(c(at(D1, 8, 0), Some("z"), 1).model("zed").entry());
        v.push(c(at(D1, 8, 1), Some("y"), 1).model("alpha").entry());
        let r = run(&v);
        let names: Vec<&str> = r.groups[0].models.iter().map(|m| m.model.as_str()).collect();
        assert_eq!(names, ["alpha", "zed", "editor", "unknown"]);
        let u = row(&r, "ko+en", "unknown").unwrap();
        assert_eq!(u.drafts, 3);
        assert_eq!(u.first_findings, 3);
        assert_eq!(u.fixed_drafts, 3);
        assert_eq!((u.per_1k, u.fixed), (None, None));
        let e = row(&r, "ko+en", "editor").unwrap();
        assert_eq!(e.drafts, 3);
        assert_eq!(e.per_1k, Some(1.0));
    }

    #[test]
    fn a_draft_started_before_the_period_is_not_counted() {
        let before = date(2026, 11, 30);
        let r = run(&[
            c(at(before, 9, 0), Some("a"), 5).model("m1").entry(),
            c(at(D1, 9, 0), Some("a"), 0).model("m1").entry(),
        ]);
        assert!(r.groups.is_empty());
    }

    #[test]
    fn period_edges() {
        let r = run(&[
            c(at(date(2026, 11, 30), 23, 59), Some("a"), 1).model("m1").entry(),
            c(at(D1, 0, 0), Some("b"), 1).model("m1").entry(),
            c(at(D2, 23, 59), Some("c"), 1).model("m1").entry(),
            c(at(date(2026, 12, 4), 0, 0), Some("d"), 1).model("m1").entry(),
        ]);
        assert_eq!(row(&r, "ko+en", "m1").unwrap().drafts, 2);
        assert_eq!(r.since, "2026-12-01");
        assert_eq!(r.until, "2026-12-03");
    }

    #[test]
    fn a_check_after_the_period_is_not_the_last() {
        let r = run(&[
            c(at(D1, 9, 0), Some("a"), 4).model("m1").entry(),
            c(at(date(2026, 12, 4), 0, 0), Some("a"), 0).model("m1").entry(),
        ]);
        let m = row(&r, "ko+en", "m1").unwrap();
        assert_eq!(m.drafts, 1);
        assert_eq!(m.fixed_drafts, 0);
    }

    #[test]
    fn a_draft_without_chars_goes_to_no_length() {
        let mut v = three([2, 1, 3], [0, 0, 1]);
        v.push(c(at(D1, 13, 0), Some("n"), 4).model("m1").chars(None).entry());
        v.push(c(at(D1, 14, 0), Some("n"), 0).model("m1").chars(None).entry());
        let r = run(&v);
        let g = &r.groups[0];
        assert_eq!(g.no_length, 1);
        let m = row(&r, "ko+en", "m1").unwrap();
        assert_eq!(m.drafts, 4);
        assert_eq!(m.chars, 3000);
        assert_eq!(m.first_findings, 10);
        assert_eq!(m.per_1k, Some(2.0));
        assert_eq!(m.fixed_drafts, 4);
        assert_eq!(m.fixed, Some(1.0 - 1.0 / 10.0));
    }

    #[test]
    fn unnamed_text_is_a_draft_of_one_check() {
        let mut v = vec![];
        for i in 0..3 {
            v.push(c(at(D1, 9, i), None, 1).model("m1").entry());
        }
        let r = run(&v);
        let m = row(&r, "ko+en", "m1").unwrap();
        assert_eq!(m.drafts, 3);
        assert_eq!(m.per_1k, Some(1.0));
        assert_eq!(m.fixed_drafts, 0);
        assert_eq!(m.fixed, None);
    }

    #[test]
    fn language_groups() {
        let r = run(&[
            c(at(D1, 9, 0), Some("a"), 1).model("m1").entry(),
            c(at(D1, 9, 1), Some("b"), 1).model("m1").lang("en").entry(),
            c(at(D1, 9, 2), Some("c"), 1).model("m1").lang("ko").entry(),
        ]);
        let langs: Vec<&str> = r.groups.iter().map(|g| g.language.as_str()).collect();
        assert_eq!(langs, ["ko", "en", "ko+en"]);
    }

    #[test]
    fn non_public_packs_fold_into_personal() {
        let r = run(&[c(at(D1, 9, 0), Some("a"), 0)
            .model("m1")
            .found(&[("core", 2), ("mine", 3), ("personal", 1), ("reader:x", 4)])
            .entry()]);
        assert_eq!(r.packs.len(), 1);
        assert_eq!(r.packs[0].pack, "core");
        assert_eq!(r.packs[0].fired, 2);
        assert_eq!(r.packs[0].top_terms, [("t".to_string(), 2)]);
        let p = r.personal.as_ref().unwrap();
        assert_eq!(p.fired, 8);
        assert!(p.top_terms.is_empty());
        assert_eq!(r.personal_packs, 3);
    }

    #[test]
    fn nothing_fired_means_no_personal() {
        let r = run(&[]);
        assert!(r.personal.is_none());
        assert_eq!(r.personal_packs, 0);
        assert!(r.groups.is_empty());
    }

    #[test]
    fn pack_version_hashes_the_list_files() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("core");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("terms.csv"), "a,b\n").unwrap();
        let pack = |named: bool| PublicPack {
            id: "core".into(),
            default: !named,
            dir: dir.clone(),
            lists: vec!["terms.csv".into()],
        };
        let e = [c(at(D1, 9, 0), Some("a"), 1).model("m1").entry()];
        let v1 = build(&e, D1, D2, &[pack(false)]).packs_used[0].version.clone().unwrap();
        assert_eq!(v1.len(), 12);
        assert!(v1.chars().all(|ch| ch.is_ascii_hexdigit()));
        fs::write(dir.join("terms.csv"), "a,c\n").unwrap();
        let v2 = build(&e, D1, D2, &[pack(false)]).packs_used[0].version.clone().unwrap();
        assert_ne!(v1, v2);
        // A named pack no check chose is not used.
        assert!(build(&e, D1, D2, &[pack(true)]).packs_used.is_empty());
    }

    #[test]
    fn a_named_pack_chosen_in_the_period_is_used() {
        let mut check = c(at(D1, 9, 0), Some("a"), 1);
        check.packs = vec!["core".into()];
        let named = PublicPack {
            id: "core".into(),
            default: false,
            dir: "nowhere".into(),
            lists: vec!["terms.csv".into()],
        };
        let r = build(&[check.entry()], D1, D2, &[named]);
        assert_eq!(r.packs_used.len(), 1);
        assert_eq!(r.packs_used[0].pack, "core");
    }

    #[test]
    fn a_missing_public_pack_is_not_found() {
        let r = run(&[c(at(D1, 9, 0), Some("a"), 1).model("m1").entry()]);
        assert_eq!(r.packs_used.len(), 1);
        assert_eq!(r.packs_used[0].pack, "core");
        assert_eq!(r.packs_used[0].version, None);
    }

    #[test]
    fn firings_outside_the_period_do_not_count_for_a_pack() {
        let r = run(&[
            c(at(date(2026, 11, 30), 12, 0), Some("a"), 5).model("m1").entry(),
            c(at(date(2026, 12, 4), 12, 0), Some("b"), 7).model("m1").entry(),
        ]);
        assert!(r.packs.is_empty(), "{:?}", r.packs);
        let r = run(&[
            c(at(date(2026, 11, 30), 12, 0), Some("a"), 5).model("m1").entry(),
            c(at(D1, 12, 0), Some("c"), 1).model("m1").entry(),
            c(at(date(2026, 12, 4), 12, 0), Some("b"), 7).model("m1").entry(),
        ]);
        assert_eq!(r.packs.len(), 1);
        assert_eq!(r.packs[0].fired, 1);
    }

    #[test]
    fn a_model_named_editor_or_unknown_is_counted_as_unknown() {
        let r = run(&[
            c(at(D1, 9, 0), Some("a"), 1).model("editor").entry(),
            c(at(D1, 9, 1), Some("b"), 1).model("unknown").entry(),
            c(at(D1, 9, 2), Some("c"), 1).entry(),
        ]);
        let names: Vec<&str> = r.groups[0].models.iter().map(|m| m.model.as_str()).collect();
        assert_eq!(names, ["unknown"]);
        let u = row(&r, "ko+en", "unknown").unwrap();
        assert_eq!(u.drafts, 3);
        assert_eq!((u.per_1k, u.fixed), (None, None));
    }

    #[test]
    fn per_1k_needs_three_measured_drafts() {
        let mut v = vec![c(at(D1, 9, 0), Some("a"), 2).model("m1").entry()];
        for (i, d) in ["b", "c"].into_iter().enumerate() {
            v.push(c(at(D1, 9, 1 + i as i8), Some(d), 2).model("m1").chars(None).entry());
            v.push(c(at(D1, 10, i as i8), Some(d), 0).model("m1").chars(None).entry());
        }
        let r = run(&v);
        let m = row(&r, "ko+en", "m1").unwrap();
        assert_eq!(m.drafts, 3);
        assert_eq!(m.chars, 1000);
        assert_eq!(m.per_1k, None);
        assert_eq!(m.fixed_drafts, 2);
        assert_eq!(m.fixed, Some(1.0));
    }

    #[test]
    fn markdown_cells_are_safe() {
        let mut v = vec![];
        for i in 0..3 {
            v.push(c(at(D1, 9, i), None, 1).model("a|b\nc\u{7}d").entry());
        }
        let mut r = run(&v);
        r.packs.push(PackRow {
            pack: "p|q\r\nx".into(),
            fired: 1,
            accepted: 0,
            overridden: 0,
            left: 1,
            top_terms: vec![],
        });
        let md = markdown(&r);
        assert!(md.contains("| a b c d |"), "{md}");
        assert!(md.contains("| p q  x |"), "{md}");
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("a|b\\nc"), "{json}");
    }

    #[test]
    fn an_own_pack_with_a_public_id_is_never_named() {
        let tmp = TempDir::new().unwrap();
        let cfg = tmp.path().join("cfg");
        let state = tmp.path().join("state");
        fs::create_dir_all(cfg.join("packs/twin")).unwrap();
        fs::write(cfg.join("config.toml"), "default_packs = [\"packs/twin\"]\n").unwrap();
        fs::write(
            cfg.join("packs/twin/pack.toml"),
            "name = \"twin\"\nlists = [\"t.csv\"]\npublic = true\n",
        )
        .unwrap();
        fs::create_dir_all(cfg.join("personal/packs/twin")).unwrap();
        fs::write(cfg.join("personal/packs/twin/pack.toml"), "name = \"twin\"\nlists = []\n").unwrap();
        fs::create_dir_all(&state).unwrap();
        let today = jiff::Zoned::now().date();
        let mut e = c(crate::record::now(), Some("a"), 0).found(&[("twin", 2)]).entry();
        if let Entry::Check(ch) = &mut e {
            ch.findings[0].term = "ownword".into();
        }
        crate::record::append(&state, &e).unwrap();
        let args = ReportArgs { since: today, until: Some(today), out: Some(tmp.path().join("out")), lists_dir: None };
        let (mut o, mut er) = (Vec::new(), Vec::new());
        assert_eq!(super::run(&args, &cfg, &state, &mut o, &mut er), 0);
        let base = format!("silverplate-report-{today}-{today}");
        for ext in ["md", "json"] {
            let text = fs::read_to_string(tmp.path().join(format!("out/{base}.{ext}"))).unwrap();
            assert!(!text.contains("twin"), "{text}");
            assert!(!text.contains("ownword"), "{text}");
            assert!(text.contains("personal"), "{text}");
        }
    }

    #[test]
    fn with_a_lists_folder_its_public_packs_are_named() {
        let tmp = TempDir::new().unwrap();
        let cfg = tmp.path().join("cfg");
        let lists = tmp.path().join("lists");
        let state = tmp.path().join("state");
        fs::create_dir_all(lists.join("packs/core")).unwrap();
        fs::write(lists.join("config.toml"), "default_packs = [\"packs/core\"]\n").unwrap();
        fs::write(
            lists.join("packs/core/pack.toml"),
            "name = \"core\"\nlists = [\"t.csv\"]\npublic = true\n",
        )
        .unwrap();
        fs::create_dir_all(&cfg).unwrap();
        fs::create_dir_all(&state).unwrap();
        let today = jiff::Zoned::now().date();
        let e = c(crate::record::now(), Some("a"), 2).entry();
        crate::record::append(&state, &e).unwrap();
        let base = format!("silverplate-report-{today}-{today}");
        for (dir, named) in [(None, false), (Some(lists.clone()), true)] {
            let out = tmp.path().join(format!("out-{named}"));
            let args = ReportArgs { since: today, until: Some(today), out: Some(out.clone()), lists_dir: dir };
            let (mut o, mut er) = (Vec::new(), Vec::new());
            assert_eq!(super::run(&args, &cfg, &state, &mut o, &mut er), 0);
            let text = fs::read_to_string(out.join(format!("{base}.md"))).unwrap();
            assert_eq!(text.contains("packs used: core@"), named, "{text}");
        }
    }
}
