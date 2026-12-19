//! Cross-document voice profiler: compares curated synonym clusters against a writer's
//! own documents symmetrically, without AI models, network access, or extra dependencies.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use silverplate_core::{detect_language, read_csv_rows, units, Action, Format, Language, Term};

use crate::folders::Folders;
use crate::lists::{self, ListOptions};
use crate::paths::suffix;
use crate::personal::{self, PersonalKind, PersonalRow, PersonalScope, MAX_REGEX_BYTES};

/// Maximum size of one scanned document or draft (2 MiB, matching `check` and MCP).
pub(crate) const MAX_INPUT: usize = 2 * 1024 * 1024;
/// Maximum number of readable documents scanned in one call.
pub(crate) const MAX_DOCS: usize = 500;

const ALLOWED_EXTENSIONS: [&str; 5] = ["md", "org", "html", "htm", "txt"];
const SKIP_DIRS: [&str; 2] = ["node_modules", "target"];

#[derive(Debug, Clone)]
pub(crate) struct ClusterMember {
    pub term: String,
    pub regex: String,
    #[allow(dead_code)]
    pub note: String,
    pub compiled: Term,
}

#[derive(Debug, Clone)]
pub(crate) struct Cluster {
    pub id: String,
    pub language: Language,
    pub members: Vec<ClusterMember>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProposalStatus {
    Proposed,
    Kept,
    AlreadyAdded,
    Covered,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct DraftHit {
    pub line: usize,
    pub matched: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Proposal {
    pub language: String,
    pub cluster: String,
    pub preferred: String,
    pub term: String,
    pub regex: String,
    pub gloss: String,
    pub source: String,
    pub preferred_docs: usize,
    pub term_docs: usize,
    pub total_docs: usize,
    pub preferred_hits: usize,
    pub term_hits: usize,
    pub status: ProposalStatus,
    pub covered_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft_hits: Option<Vec<DraftHit>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct ScanSummary {
    pub ko_docs: usize,
    pub en_docs: usize,
    pub skipped: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ScanResult {
    pub clusters_source: String,
    pub summary: ScanSummary,
    pub proposals: Vec<Proposal>,
}

#[derive(Debug, Clone)]
pub(crate) struct DraftInput {
    pub text: String,
    pub format: Format,
}

#[derive(Debug, Clone)]
pub(crate) struct ScanOptions {
    pub paths: Vec<PathBuf>,
    pub language: Option<Language>,
    pub min_docs: Option<usize>,
    pub clusters_file: Option<PathBuf>,
    pub draft: Option<DraftInput>,
    pub pack: Option<String>,
    pub folders: Folders,
}

fn lang_code(lang: Language) -> &'static str {
    match lang {
        Language::Korean => "ko",
        Language::English => "en",
    }
}

fn parse_csv_lines(text: &str) -> Vec<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
    read_csv_rows(lines)
}

fn infer_row_language(
    name: &str,
    cluster_id: &str,
    default_lang: Option<Language>,
) -> Result<Language, String> {
    if let Some(lang) = default_lang {
        return Ok(lang);
    }
    if cluster_id.starts_with("ko/") {
        return Ok(Language::Korean);
    }
    if cluster_id.starts_with("en/") {
        return Ok(Language::English);
    }
    Err(format!(
        "{name}: cluster `{cluster_id}` needs a language (--language, ko.csv/en.csv filename, or ko/ / en/ prefix)"
    ))
}

fn lang_key(lang: Language) -> u8 {
    match lang {
        Language::Korean => 0,
        Language::English => 1,
    }
}

/// Load synonym clusters from CSV text. When `default_language` is `None`, each cluster id
/// must start with `ko/` or `en/`.
pub(crate) fn load_clusters_csv(
    name: &str,
    text: &str,
    default_language: Option<Language>,
) -> Result<Vec<Cluster>, String> {
    let mut rows = parse_csv_lines(text).into_iter();
    let header = rows
        .next()
        .ok_or_else(|| format!("{name}: missing header row (need cluster,term,regex)"))?;
    let col = |wanted: &str| {
        header
            .iter()
            .position(|h| h.trim().eq_ignore_ascii_case(wanted))
    };
    let c_col = col("cluster").ok_or_else(|| format!("{name}: missing required column `cluster`"))?;
    let t_col = col("term").ok_or_else(|| format!("{name}: missing required column `term`"))?;
    let r_col = col("regex").ok_or_else(|| format!("{name}: missing required column `regex`"))?;
    let n_col = col("note");

    let mut clusters: Vec<Cluster> = Vec::new();
    let mut cluster_idx: HashMap<(u8, String), usize> = HashMap::new();
    let mut seen_terms: HashSet<(u8, String)> = HashSet::new();

    for (offset, row) in rows.enumerate() {
        let row_num = offset + 2;
        let get = |idx: usize| row.get(idx).map(|s| s.trim()).unwrap_or("");
        let cid = get(c_col);
        let term = get(t_col);
        let regex = get(r_col);
        let note = n_col.map(get).unwrap_or("");
        if cid.is_empty() {
            return Err(format!("{name}: row {row_num}: empty cluster id"));
        }
        if term.is_empty() {
            return Err(format!("{name}: row {row_num}: empty term in cluster `{cid}`"));
        }
        if regex.len() > MAX_REGEX_BYTES {
            return Err(format!(
                "{name}: {term}: regex is longer than {MAX_REGEX_BYTES} bytes ({} bytes)",
                regex.len()
            ));
        }
        let language = infer_row_language(name, cid, default_language)?;
        let term_key = (lang_key(language), term.to_ascii_lowercase());
        if !seen_terms.insert(term_key) {
            return Err(format!(
                "{name}: duplicate term `{term}` for language `{}` (terms must appear in at most one cluster per language)",
                lang_code(language)
            ));
        }
        let compiled = Term::compile(name, term, regex).map_err(|e| e.to_string())?;
        let member = ClusterMember {
            term: term.to_string(),
            regex: regex.to_string(),
            note: note.to_string(),
            compiled,
        };
        let key = (lang_key(language), cid.to_string());
        if let Some(&idx) = cluster_idx.get(&key) {
            clusters[idx].members.push(member);
        } else {
            cluster_idx.insert(key, clusters.len());
            clusters.push(Cluster {
                id: cid.to_string(),
                language,
                members: vec![member],
            });
        }
    }

    if clusters.is_empty() {
        return Err(format!("{name}: no clusters found"));
    }
    for cluster in &clusters {
        if cluster.members.len() < 2 {
            return Err(format!(
                "{name}: cluster `{}` has fewer than 2 members",
                cluster.id
            ));
        }
    }
    Ok(clusters)
}

fn load_clusters_file(path: &Path, forced_language: Option<Language>) -> Result<Vec<Cluster>, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{}: not UTF-8", path.display()))?;
    let by_name = match path.file_name().and_then(|n| n.to_str()) {
        Some(n) if n.eq_ignore_ascii_case("ko.csv") => Some(Language::Korean),
        Some(n) if n.eq_ignore_ascii_case("en.csv") => Some(Language::English),
        _ => forced_language,
    };
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("clusters");
    load_clusters_csv(name, &text, by_name)
}

/// Load `voice/ko.csv` and/or `voice/en.csv` from a lists directory.
pub(crate) fn load_clusters_dir(lists_dir: &Path) -> Result<Vec<Cluster>, String> {
    let voice_dir = lists_dir.join("voice");
    let mut all = Vec::new();
    let mut found_any = false;
    for (file, lang) in [("ko.csv", Language::Korean), ("en.csv", Language::English)] {
        let path = voice_dir.join(file);
        if path.is_file() {
            found_any = true;
            let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let text = String::from_utf8(bytes).map_err(|_| format!("{}: not UTF-8", path.display()))?;
            all.extend(load_clusters_csv(&format!("voice/{file}"), &text, Some(lang))?);
        }
    }
    if !found_any {
        return Err(format!(
            "no voice cluster files found in {} (expected ko.csv and/or en.csv)",
            voice_dir.display()
        ));
    }
    Ok(all)
}

fn has_allowed_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ALLOWED_EXTENSIONS.iter().any(|a| ext.eq_ignore_ascii_case(a)))
}

fn should_skip_child(name: &OsString) -> bool {
    let s = name.to_string_lossy();
    s.starts_with('.') || SKIP_DIRS.iter().any(|d| s == *d)
}

fn collect_files(
    path: &Path,
    is_root: bool,
    out: &mut Vec<PathBuf>,
    summary: &mut ScanSummary,
) -> Result<(), String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if is_root => return Err(format!("{}: {e}", path.display())),
        Err(e) => {
            summary.skipped += 1;
            summary.warnings.push(format!("{}: {e}", file_label(path)));
            return Ok(());
        }
    };
    if meta.file_type().is_symlink() {
        summary.skipped += 1;
        summary
            .warnings
            .push(format!("skipped symlink {}", file_label(path)));
        return Ok(());
    }
    if meta.is_file() {
        if is_root || has_allowed_extension(path) {
            out.push(path.to_path_buf());
        }
        return Ok(());
    }
    if meta.is_dir() {
        let read_dir = match fs::read_dir(path) {
            Ok(rd) => rd,
            Err(e) if is_root => return Err(format!("{}: {e}", path.display())),
            Err(e) => {
                summary.skipped += 1;
                summary.warnings.push(format!("{}: {e}", file_label(path)));
                return Ok(());
            }
        };
        let mut entries: Vec<(OsString, PathBuf)> = Vec::new();
        for entry in read_dir {
            match entry {
                Ok(e) => {
                    let name = e.file_name();
                    if should_skip_child(&name) {
                        continue;
                    }
                    entries.push((name, e.path()));
                }
                Err(e) => {
                    summary.skipped += 1;
                    summary.warnings.push(format!("{}: {e}", file_label(path)));
                }
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, child) in entries {
            collect_files(&child, false, out, summary)?;
        }
    }
    Ok(())
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_string()
}

fn format_gloss(
    lang: Language,
    preferred: &str,
    term: &str,
    preferred_docs: usize,
    term_docs: usize,
    total_docs: usize,
) -> String {
    match lang {
        Language::Korean => format!(
            "{preferred} (내 글 {total_docs}편 중 {preferred} {preferred_docs}편, {term} {term_docs}편)"
        ),
        Language::English => format!(
            "{preferred} (in your writing: {preferred} in {preferred_docs}/{total_docs} docs, {term} in {term_docs}/{total_docs})"
        ),
    }
}

fn personal_status(
    rows: &[PersonalRow],
    term: &str,
    target_pack: Option<&str>,
) -> Option<ProposalStatus> {
    let matches_keep_scope = |scope: &PersonalScope| match (scope, target_pack) {
        (PersonalScope::All, _) => true,
        (PersonalScope::Pack(id), Some(target)) => id == target,
        _ => false,
    };
    let matches_replace_scope = |scope: &PersonalScope| match (scope, target_pack) {
        (PersonalScope::All, None) => true,
        (PersonalScope::Pack(id), Some(target)) => id == target,
        _ => false,
    };
    if rows.iter().any(|r| {
        matches_keep_scope(&r.scope)
            && matches!(r.kind, PersonalKind::Keep)
            && r.term.eq_ignore_ascii_case(term)
    }) {
        return Some(ProposalStatus::Kept);
    }
    if rows.iter().any(|r| {
        matches_replace_scope(&r.scope)
            && matches!(r.kind, PersonalKind::Replace(_))
            && r.term.eq_ignore_ascii_case(term)
    }) {
        return Some(ProposalStatus::AlreadyAdded);
    }
    None
}

fn covered_by_list(
    term: &str,
    loaded: &lists::Loaded,
) -> Option<String> {
    let active = loaded.main_terms.as_ref().unwrap_or(&loaded.terms);
    for row in active.iter() {
        if row.action != Action::Replace {
            continue;
        }
        let origin = loaded.origin(&row.term).unwrap_or("list");
        if origin == "personal" {
            continue;
        }
        let same = row.term.eq_ignore_ascii_case(term);
        let full_match = if same {
            true
        } else {
            row.find_iter(term)
                .any(|m| matches!(m, Ok(range) if range.start == 0 && range.end == term.len()))
        };
        if full_match {
            return Some(origin.to_string());
        }
    }
    None
}

/// Scan the writer's documents against synonym clusters and produce ranked proposals.
pub(crate) fn scan(opts: &ScanOptions) -> Result<ScanResult, String> {
    if opts.paths.is_empty() {
        return Err("give at least one file or folder to scan".to_string());
    }
    if opts.min_docs == Some(0) {
        return Err("min_docs must be at least 1".to_string());
    }
    if let Some(id) = &opts.pack {
        if !lists::valid_pack_id(id) {
            return Err(format!(
                "{id} is not a pack id: use lowercase Latin letters, digits and hyphens"
            ));
        }
    }

    let (clusters, clusters_source) = match &opts.clusters_file {
        Some(file) => (load_clusters_file(file, opts.language)?, file_label(file)),
        None => {
            let (lists_dir, _) = opts.folders.lists_dir().map_err(|e| e.to_string())?;
            (load_clusters_dir(&lists_dir)?, "lists/voice".to_string())
        }
    };

    let mut summary = ScanSummary::default();
    let mut candidates = Vec::new();
    for path in &opts.paths {
        collect_files(path, true, &mut candidates, &mut summary)?;
    }

    // [cluster_index][member_index] -> (doc_freq, total_hits)
    let mut stats: Vec<Vec<(usize, usize)>> = clusters
        .iter()
        .map(|c| vec![(0, 0); c.members.len()])
        .collect();
    let mut hit_cap = false;

    for path in candidates {
        if summary.ko_docs + summary.en_docs >= MAX_DOCS {
            hit_cap = true;
            summary.skipped += 1;
            continue;
        }
        let meta = match fs::metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                summary.skipped += 1;
                summary
                    .warnings
                    .push(format!("skipped {}: {e}", file_label(&path)));
                continue;
            }
        };
        if meta.len() > MAX_INPUT as u64 {
            summary.skipped += 1;
            summary.warnings.push(format!(
                "skipped {}: larger than 2 MB ({} bytes)",
                file_label(&path),
                meta.len()
            ));
            continue;
        }
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                summary.skipped += 1;
                summary
                    .warnings
                    .push(format!("skipped {}: {e}", file_label(&path)));
                continue;
            }
        };
        let text = match String::from_utf8(bytes) {
            Ok(t) => t,
            Err(_) => {
                summary.skipped += 1;
                summary
                    .warnings
                    .push(format!("skipped {}: not UTF-8", file_label(&path)));
                continue;
            }
        };
        let format = Format::from_suffix(&suffix(&path.to_string_lossy()));
        let doc_lang = match detect_language(&text, format) {
            Ok(l) => l,
            Err(e) => {
                summary.skipped += 1;
                summary
                    .warnings
                    .push(format!("skipped {}: {e}", file_label(&path)));
                continue;
            }
        };
        if let Some(forced) = opts.language {
            if doc_lang != forced {
                summary.skipped += 1;
                continue;
            }
        }
        let doc_units = match units(&text, format) {
            Ok(u) => u,
            Err(e) => {
                summary.skipped += 1;
                summary
                    .warnings
                    .push(format!("skipped {}: {e}", file_label(&path)));
                continue;
            }
        };
        let prose_units: Vec<&str> = doc_units
            .iter()
            .filter(|u| !u.raw.trim_start().starts_with('|'))
            .map(|u| u.prose.as_str())
            .collect();

        match doc_lang {
            Language::Korean => summary.ko_docs += 1,
            Language::English => summary.en_docs += 1,
        }

        for (ci, cluster) in clusters.iter().enumerate() {
            if cluster.language != doc_lang {
                continue;
            }
            for (mi, member) in cluster.members.iter().enumerate() {
                let mut doc_hits = 0usize;
                for prose in &prose_units {
                    for found in member.compiled.find_iter(prose) {
                        match found {
                            Ok(_) => doc_hits += 1,
                            Err(e) => {
                                summary.warnings.push(format!(
                                    "{}: {e}",
                                    cluster.id
                                ));
                                break;
                            }
                        }
                    }
                }
                if doc_hits > 0 {
                    stats[ci][mi].0 += 1;
                    stats[ci][mi].1 += doc_hits;
                }
            }
        }
    }

    if hit_cap {
        summary
            .warnings
            .push(format!("more than {MAX_DOCS} documents found; scanned the first {MAX_DOCS}"));
    }
    if summary.ko_docs + summary.en_docs == 0 {
        return Err("no readable documents found".to_string());
    }

    let source = format!("voice {}", personal::today());
    let mut proposals: Vec<(Proposal, &Term)> = Vec::new();

    for (lang, total_docs) in [
        (Language::Korean, summary.ko_docs),
        (Language::English, summary.en_docs),
    ] {
        if total_docs == 0 {
            continue;
        }
        let has_lang_clusters = clusters.iter().any(|c| c.language == lang);
        if total_docs < 5 && has_lang_clusters {
            summary.warnings.push(format!(
                "fewer than 5 {} documents ({total_docs}); counts may reflect one topic",
                lang_code(lang)
            ));
        }
        let min_docs = opts.min_docs.unwrap_or_else(|| 3usize.max(total_docs.div_ceil(4)));
        let max_other_docs = total_docs / 10;

        for (ci, cluster) in clusters.iter().enumerate() {
            if cluster.language != lang {
                continue;
            }
            let mut order: Vec<usize> = (0..cluster.members.len()).collect();
            order.sort_by(|&a, &b| {
                stats[ci][b]
                    .0
                    .cmp(&stats[ci][a].0)
                    .then_with(|| stats[ci][b].1.cmp(&stats[ci][a].1))
                    .then_with(|| a.cmp(&b))
            });
            let pref_idx = order[0];
            let (pref_docs, pref_hits) = stats[ci][pref_idx];
            if pref_docs < min_docs {
                continue;
            }
            let pref_member = &cluster.members[pref_idx];
            for &other_idx in &order[1..] {
                let (other_docs, other_hits) = stats[ci][other_idx];
                if other_docs > max_other_docs {
                    continue;
                }
                if pref_docs < 4 * other_docs.max(1) {
                    continue;
                }
                let other = &cluster.members[other_idx];
                let gloss = format_gloss(
                    lang,
                    &pref_member.term,
                    &other.term,
                    pref_docs,
                    other_docs,
                    total_docs,
                );
                proposals.push((
                    Proposal {
                        language: lang_code(lang).to_string(),
                        cluster: cluster.id.clone(),
                        preferred: pref_member.term.clone(),
                        term: other.term.clone(),
                        regex: other.regex.clone(),
                        gloss,
                        source: source.clone(),
                        preferred_docs: pref_docs,
                        term_docs: other_docs,
                        total_docs,
                        preferred_hits: pref_hits,
                        term_hits: other_hits,
                        status: ProposalStatus::Proposed,
                        covered_by: None,
                        draft_hits: None,
                    },
                    &other.compiled,
                ));
            }
        }
    }

    proposals.sort_by(|(a, _), (b, _)| {
        let gap_a = a.preferred_docs.saturating_sub(a.term_docs);
        let gap_b = b.preferred_docs.saturating_sub(b.term_docs);
        gap_b
            .cmp(&gap_a)
            .then_with(|| b.preferred_docs.cmp(&a.preferred_docs))
            .then_with(|| a.cluster.cmp(&b.cluster))
            .then_with(|| a.term.cmp(&b.term))
    });

    let personal_rows = match personal::list(&opts.folders.personal_dir()) {
        Ok(rows) => rows,
        Err(e) => {
            summary
                .warnings
                .push(format!("could not read personal rows: {e}"));
            Vec::new()
        }
    };

    let mut active_lists: HashMap<u8, Option<lists::Loaded>> = HashMap::new();
    for lang in [Language::Korean, Language::English] {
        let code = lang_code(lang);
        if !proposals.iter().any(|(p, _)| p.language == code) {
            continue;
        }
        let loaded = opts.folders.load(ListOptions {
            config_dir: PathBuf::new(),
            project_dir: None,
            default_packs: true,
            extra_terms: Vec::new(),
            reader: None,
            packs: Vec::new(),
            language: Some(lang),
            personal_dir: Some(opts.folders.personal_dir()),
        });
        match loaded {
            Ok(l) => {
                active_lists.insert(lang_key(lang), Some(l));
            }
            Err(e) => {
                summary
                    .warnings
                    .push(format!("could not load {code} word lists for overlap check: {e}"));
                active_lists.insert(lang_key(lang), None);
            }
        }
    }

    let draft_units = match &opts.draft {
        Some(draft) => Some(units(&draft.text, draft.format).map_err(|e| e.to_string())?),
        None => None,
    };

    let mut final_proposals = Vec::with_capacity(proposals.len());
    for (mut p, compiled) in proposals {
        if let Some(status) = personal_status(&personal_rows, &p.term, opts.pack.as_deref()) {
            p.status = status;
        } else {
            let lang = if p.language == "ko" {
                Language::Korean
            } else {
                Language::English
            };
            if let Some(Some(loaded)) = active_lists.get(&lang_key(lang)) {
                if let Some(origin) = covered_by_list(&p.term, loaded) {
                    p.status = ProposalStatus::Covered;
                    p.covered_by = Some(origin);
                }
            }
        }
        if let Some(du) = &draft_units {
            let mut hits = Vec::new();
            for unit in du {
                for found in compiled.find_iter(&unit.prose) {
                    match found {
                        Ok(range) => hits.push(DraftHit {
                            line: unit.line,
                            matched: unit.prose[range].to_string(),
                        }),
                        Err(e) => {
                            summary.warnings.push(format!("{}: {e}", p.cluster));
                            break;
                        }
                    }
                }
            }
            p.draft_hits = Some(hits);
        }
        final_proposals.push(p);
    }

    Ok(ScanResult {
        clusters_source,
        summary,
        proposals: final_proposals,
    })
}

/// Format a [`ScanResult`] as plain text for the CLI and MCP text response.
pub(crate) fn format_text(result: &ScanResult) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "scanned {} ko docs, {} en docs; skipped {} ({})",
        result.summary.ko_docs,
        result.summary.en_docs,
        result.summary.skipped,
        result.clusters_source
    ));
    for warning in &result.summary.warnings {
        lines.push(format!("warning: {warning}"));
    }
    if result.proposals.is_empty() {
        lines.push("no proposals found".to_string());
    } else {
        for p in &result.proposals {
            let status = match (p.status, &p.covered_by) {
                (ProposalStatus::Proposed, _) => String::new(),
                (ProposalStatus::Kept, _) => " [kept]".to_string(),
                (ProposalStatus::AlreadyAdded, _) => " [already added]".to_string(),
                (ProposalStatus::Covered, Some(by)) => format!(" [covered by {by}]"),
                (ProposalStatus::Covered, None) => " [covered]".to_string(),
            };
            lines.push(format!(
                "{} {}: {} → {}{} ({}: {}/{} docs, {}: {}/{} docs)",
                p.language,
                p.cluster,
                p.term,
                p.preferred,
                status,
                p.preferred,
                p.preferred_docs,
                p.total_docs,
                p.term,
                p.term_docs,
                p.total_docs,
            ));
            if let Some(hits) = &p.draft_hits {
                for hit in hits {
                    lines.push(format!("  draft: line {}: \"{}\"", hit.line, hit.matched));
                }
            }
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn write_lists(root: &Path, en_csv: &str, ko_csv: &str, extra_pack_csv: Option<&str>) -> Folders {
        let lists = root.join("lists");
        fs::create_dir_all(lists.join("voice")).unwrap();
        if let Some(csv) = extra_pack_csv {
            fs::create_dir_all(lists.join("packs/plain-en")).unwrap();
            fs::write(lists.join("config.toml"), "default_packs = [\"packs/plain-en\"]\n").unwrap();
            fs::write(lists.join("packs/plain-en/pack.toml"), "name = \"plain-en\"\nlists = [\"terms.csv\"]\n").unwrap();
            fs::write(lists.join("packs/plain-en/terms.csv"), csv).unwrap();
        } else {
            fs::write(lists.join("config.toml"), "default_packs = []\n").unwrap();
        }
        if !en_csv.is_empty() {
            fs::write(lists.join("voice/en.csv"), en_csv).unwrap();
        }
        if !ko_csv.is_empty() {
            fs::write(lists.join("voice/ko.csv"), ko_csv).unwrap();
        }
        let user = root.join("user");
        fs::create_dir_all(&user).unwrap();
        Folders::with_lists(user, lists)
    }

    #[test]
    fn cluster_loader_enforces_header_size_uniqueness_and_regex() {
        let ok = load_clusters_csv(
            "voice/en.csv",
            "\u{feff}# comment\n\ncluster,term,regex,note\n\
             en/use,use,\\buse[ds]?\\b,plain\n\
             en/use,utilize,\\butili[sz]e[ds]?\\b,formal\n",
            Some(Language::English),
        )
        .unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].members.len(), 2);

        // Missing column.
        assert!(load_clusters_csv("bad.csv", "cluster,term\na,b\n", Some(Language::English)).is_err());
        // Single-member cluster.
        assert!(load_clusters_csv("bad.csv", "cluster,term,regex\nen/a,use,\n", Some(Language::English)).is_err());
        // Duplicate term across clusters in the same language.
        let dup = "cluster,term,regex\nen/a,use,\nen/a,apply,\nen/b,USE,\nen/b,employ,\n";
        assert!(load_clusters_csv("dup.csv", dup, Some(Language::English))
            .unwrap_err()
            .contains("duplicate term"));
        // Invalid regex.
        let bad_rx = "cluster,term,regex\nen/a,use,(bad\nen/a,apply,\n";
        assert!(load_clusters_csv("rx.csv", bad_rx, Some(Language::English)).is_err());
        // Oversized regex.
        let long_rx = format!("cluster,term,regex\nen/a,use,{}\nen/a,apply,\n", "a".repeat(MAX_REGEX_BYTES + 1));
        assert!(load_clusters_csv("len.csv", &long_rx, Some(Language::English))
            .unwrap_err()
            .contains("500"));
        // Missing dir error names voice/.
        let t = TempDir::new().unwrap();
        assert!(load_clusters_dir(t.path()).unwrap_err().contains("voice"));
    }

    #[test]
    fn scoring_is_symmetric_and_respects_thresholds_and_thin_warning() {
        let t = TempDir::new().unwrap();
        let en = "cluster,term,regex,note\n\
                  en/give,give,\\bgiv(?:e|es|en|ing)\\b,plain\n\
                  en/give,provide,\\bprovid(?:e[ds]?|ing)\\b,formal\n\
                  en/bal,show,\\bshow(?:s|ed|ing)?\\b,plain\n\
                  en/bal,display,\\bdisplay(?:s|ed|ing)?\\b,other\n";
        let folders = write_lists(t.path(), en, "", None);
        let corpus = t.path().join("docs");
        fs::create_dir_all(&corpus).unwrap();
        // Writer prefers formal `provide` and balances `show`/`display`.
        for i in 1..=4 {
            fs::write(
                corpus.join(format!("p{i}.md")),
                "We provide logs. We show and display charts.\n",
            )
            .unwrap();
        }
        let res = scan(&ScanOptions {
            paths: vec![corpus],
            language: None,
            min_docs: None,
            clusters_file: None,
            draft: None,
            pack: None,
            folders,
        })
        .unwrap();
        assert_eq!(res.summary.en_docs, 4);
        assert!(
            res.summary.warnings.iter().any(|w| w.contains("fewer than 5")),
            "{:?}",
            res.summary.warnings
        );
        assert_eq!(res.proposals.len(), 1, "{:?}", res.proposals);
        let p = &res.proposals[0];
        assert_eq!(p.preferred, "provide");
        assert_eq!(p.term, "give");
        assert_eq!((p.preferred_docs, p.term_docs, p.total_docs), (4, 0, 4));
        assert_eq!(p.source, format!("voice {}", personal::today()));
    }

    #[test]
    fn strips_code_urls_tables_skip_markers_and_references_and_skips_hidden_dirs_and_symlinks() {
        let t = TempDir::new().unwrap();
        let en = "cluster,term,regex,note\n\
                  en/use,use,\\buse[ds]?\\b,plain\n\
                  en/use,utilize,\\butili[sz]e[ds]?\\b,formal\n";
        let folders = write_lists(t.path(), en, "", None);
        let corpus = t.path().join("docs");
        fs::create_dir_all(corpus.join(".hidden")).unwrap();
        fs::create_dir_all(corpus.join("node_modules")).unwrap();
        fs::create_dir_all(corpus.join("target")).unwrap();
        for i in 1..=5 {
            fs::write(
                corpus.join(format!("d{i}.md")),
                "---\ntitle: utilize\n---\n\
                 We use simple notes.\n\
                 `utilize` and https://example.com/utilize\n\
                 | utilize | value |\n\
                 ```text\nutilize\n```\n\
                 <!-- silverplate: off -->\nutilize\n<!-- silverplate: on -->\n\
                 ## References\n\
                 Do not utilize this citation.\n",
            )
            .unwrap();
        }
        fs::write(corpus.join(".hidden/x.md"), "utilize utilize utilize\n").unwrap();
        fs::write(corpus.join("node_modules/x.md"), "utilize utilize utilize\n").unwrap();
        fs::write(corpus.join("target/x.md"), "utilize utilize utilize\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(corpus.join("d1.md"), corpus.join("link.md")).unwrap();

        let res = scan(&ScanOptions {
            paths: vec![corpus],
            language: Some(Language::English),
            min_docs: None,
            clusters_file: None,
            draft: Some(DraftInput {
                text: "We utilize it here.\n".to_string(),
                format: Format::Markdown,
            }),
            pack: None,
            folders,
        })
        .unwrap();
        assert_eq!(res.summary.en_docs, 5);
        #[cfg(unix)]
        assert!(res.summary.skipped >= 1);
        assert_eq!(res.proposals.len(), 1);
        let p = &res.proposals[0];
        assert_eq!(p.preferred, "use");
        assert_eq!(p.term, "utilize");
        assert_eq!(p.term_docs, 0);
        assert_eq!(p.draft_hits.as_deref(), Some(&[DraftHit { line: 1, matched: "utilize".into() }][..]));
    }

    #[test]
    fn marks_kept_already_added_and_covered_proposals_and_leaks_no_paths() {
        let t = TempDir::new().unwrap();
        let en = "cluster,term,regex,note\n\
                  en/use,use,\\buse[ds]?\\b,plain\n\
                  en/use,utilize,\\butili[sz]e[ds]?\\b,formal\n\
                  en/use,employ,\\bemploy(?:s|ed|ing)?\\b,formal\n\
                  en/use,leverage,\\bleverag(?:e[ds]?|ing)\\b,formal\n";
        let plain = "term,regex,gloss,action\nutilize,\\butili[sz](?:e|es|ed|ing)\\b,use,replace\n";
        let folders = write_lists(t.path(), en, "", Some(plain));
        let state = t.path().join("state");
        personal::add(
            &folders.personal_dir(),
            &state,
            &PersonalRow {
                term: "employ".into(),
                regex: None,
                kind: PersonalKind::Keep,
                scope: PersonalScope::All,
                source: "me 2026-12-19".into(),
            },
            None,
        )
        .unwrap();
        personal::add(
            &folders.personal_dir(),
            &state,
            &PersonalRow {
                term: "leverage".into(),
                regex: None,
                kind: PersonalKind::Replace("use".into()),
                scope: PersonalScope::Pack("my-voice".into()),
                source: "voice 2026-12-19".into(),
            },
            Some("My voice"),
        )
        .unwrap();

        let corpus = t.path().join("private-notes");
        fs::create_dir_all(&corpus).unwrap();
        for i in 1..=5 {
            fs::write(corpus.join(format!("n{i}.md")), "We use tools every day.\n").unwrap();
        }
        let res = scan(&ScanOptions {
            paths: vec![corpus.clone()],
            language: Some(Language::English),
            min_docs: None,
            clusters_file: None,
            draft: None,
            pack: Some("my-voice".into()),
            folders,
        })
        .unwrap();
        let status_of = |term: &str| {
            let p = res.proposals.iter().find(|p| p.term == term).unwrap();
            (p.status, p.covered_by.as_deref())
        };
        assert_eq!(status_of("employ"), (ProposalStatus::Kept, None));
        assert_eq!(status_of("leverage"), (ProposalStatus::AlreadyAdded, None));
        assert_eq!(status_of("utilize"), (ProposalStatus::Covered, Some("plain-en")));
        let serialized = serde_json::to_string(&res).unwrap();
        assert!(!serialized.contains(&corpus.display().to_string()), "{serialized}");
        assert!(!serialized.contains("private-notes"), "{serialized}");
    }
}
