//! The golden apple prompt: writing guidance plus the merged word list, so a draft
//! is written with the fitting words from the start.

use silverplate_core::{Action, Audience};

use super::Mode;
use crate::lists::{Loaded, NamedPack, ReaderLayer};

/// The most guide characters the prompt carries before it warns.
pub(crate) const GUIDANCE_BUDGET: usize = 8_000;

/// The most characters of one chosen pack's guidance before it warns; counted apart from
/// `GUIDANCE_BUDGET`, so a pack chosen for one kind of document never crowds the rest.
pub(crate) const NAMED_PACK_BUDGET: usize = 2_000;

/// The most characters of a reader's correction history before it warns; kept apart from
/// `GUIDANCE_BUDGET` because a history only grows.
pub(crate) const HISTORY_BUDGET: usize = 3_000;

/// The load warnings, plus one when the guide texts are over `GUIDANCE_BUDGET`, one per
/// chosen pack over `NAMED_PACK_BUDGET`, and one when the reader's history is over
/// `HISTORY_BUDGET`.
pub(crate) fn warnings(loaded: &Loaded) -> Vec<String> {
    let mut out = loaded.warnings.clone();
    let chars: usize = loaded.guides.iter().map(|g| g.chars().count()).sum();
    if chars > GUIDANCE_BUDGET {
        out.push(format!(
            "the guidance is {chars} characters, over the budget of {GUIDANCE_BUDGET}; shorten the guide texts"
        ));
    }
    for pack in &loaded.chosen {
        let chars = pack.text.chars().count();
        if chars > NAMED_PACK_BUDGET {
            out.push(format!(
                "the guide of pack `{}` is {chars} characters, over its budget of {NAMED_PACK_BUDGET}; shorten it",
                pack.id
            ));
        }
    }
    if let Some(history) = &loaded.history {
        let chars = history.chars().count();
        if chars > HISTORY_BUDGET {
            out.push(format!(
                "the reader's history is {chars} characters, over the budget of {HISTORY_BUDGET}; move older lines out of it"
            ));
        }
    }
    out
}

/// The prompt text for `loaded`; `readers` are the known reader layers, offered when
/// none was chosen, and `packs` the packs chosen by name, offered when none was chosen.
pub(crate) fn golden_apple(
    loaded: &Loaded,
    readers: &[ReaderLayer],
    packs: &[NamedPack],
    mode: Mode,
) -> String {
    let engineer = loaded.audience == Audience::Engineer;
    let mut out = String::from(if engineer {
        "Write this document for an engineer reader"
    } else {
        "Write this report for management"
    });
    if let Some(reader) = &loaded.reader {
        out.push_str(&format!(
            " \u{2014} reader: {} (`{}`)",
            reader.name, reader.id
        ));
    }
    out.push_str(". Use the words below while you draft, not only afterwards.\n");
    let warnings = warnings(loaded);
    if !warnings.is_empty() {
        out.push_str("\n## Warnings\n");
        for w in &warnings {
            out.push_str(&format!("- {w}\n"));
        }
    }
    if !loaded.guides.is_empty() {
        out.push_str("\n## Guidance\n");
        out.push_str(&loaded.guides.join("\n\n"));
        out.push('\n');
    }
    for pack in &loaded.chosen {
        out.push_str(&format!(
            "\n## Guide for this document: {} (`{}`)\n",
            pack.name, pack.id
        ));
        out.push_str(&pack.text);
        out.push('\n');
    }
    if let Some(history) = &loaded.history {
        out.push_str(
            "\n## Correction history\nWhat was corrected in earlier documents for this reader \
(the reader's `history` file); read it before you draft.\n\n",
        );
        out.push_str(history.trim_end());
        out.push('\n');
    }
    if loaded.reader.is_none() && !readers.is_empty() {
        let list: Vec<String> = readers
            .iter()
            .map(|r| match r.audience {
                Audience::Engineer => format!("{} ({}; engineer)", r.id, r.name),
                Audience::Management => format!("{} ({})", r.id, r.name),
            })
            .collect();
        out.push_str(&format!(
            "\nReaders with their own words: {}. The words below are the general ones, for management; if the \
report is for one of these readers, ask the user to start this prompt again with `reader` set to \
that id (Claude Code: `/mcp__silverplate__golden_apple <id>`).\n",
            list.join(", ")
        ));
    }
    let offered: Vec<&NamedPack> = packs
        .iter()
        .filter(|p| p.loads_for(loaded.language))
        .collect();
    let label = |p: &&NamedPack| {
        if p.name == p.id {
            p.id.clone()
        } else {
            format!("{} ({})", p.id, p.name)
        }
    };
    let registers: Vec<String> = offered.iter().filter(|p| p.register).map(label).collect();
    if loaded.register.is_none() && !registers.is_empty() {
        out.push_str(&format!(
            "\nRegisters (sentence endings for the kind of writing): {}. No register is chosen, so \
sentence endings are not checked. Choose the one that fits this document, get the guidance again \
with `packs` set to its id, and pass the same id to the checks (`packs`, or `check --pack`).\n",
            registers.join(", ")
        ));
    }
    let non_register_chosen = loaded
        .chosen
        .iter()
        .any(|c| packs.iter().any(|p| p.id == c.id && !p.register));
    let others: Vec<String> = offered.iter().filter(|p| !p.register).map(label).collect();
    if !non_register_chosen && !others.is_empty() {
        out.push_str(&format!(
            "\nGuides for one kind of document: {}. If the document is one of these, get the \
guidance again with `packs` set to its id (the writing_guide tool, or this prompt's `packs` \
argument).\n",
            others.join(", ")
        ));
    }
    out.push_str("\n## Words\n");
    if loaded.terms.is_empty() {
        out.push_str("No words are configured, so there is nothing to apply from a list.\n");
    }
    for t in loaded.terms.iter() {
        let line = match (t.action, t.gloss.is_empty()) {
            (Action::Replace, false) => format!("- {} \u{2192} {}", t.term, t.gloss),
            (Action::Replace, true) => format!("- {} \u{2192} (rewrite in plain words)", t.term),
            (Action::Explain, false) => format!(
                "- {}: explain at first use, e.g. \"{}({})\"",
                t.term, t.gloss, t.term
            ),
            (Action::Explain, true) => format!(
                "- {}: explain at first use, as \"plain words({})\"",
                t.term, t.term
            ),
            (Action::Keep, _) => format!("- {}: keep as written", t.term),
        };
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str(
        "\n## Keep the substance\nPlain words keep the numbers, the scale and the decision \
being asked for. Never trade a number that carries the argument for a vaguer phrase.\n",
    );
    out.push_str("\n## Before you finish\n1. Run check_text on the draft");
    if mode == Mode::Local {
        out.push_str(" with document set to the draft's file name or title");
    }
    if let Some(reader) = &loaded.reader {
        out.push_str(&format!(" and reader \"{}\"", reader.id));
    }
    let who = if loaded.reader.is_some() {
        "this reader"
    } else {
        "an executive"
    };
    out.push_str(&format!(
        ", and fix every finding.\n2. Reread the draft as {who} would, and fix any word \
that would stop them. Give this read to a fresh agent with no edit history if you can; if you \
cannot, tell the user the independent read was not done.\n"
    ));
    if mode == Mode::Local {
        out.push_str(
            "3. If the writer disagrees with a finding (\"keep this word\", \"use X instead\"), propose one \
personal row and wait for a yes. Show the word, keep or the wording to use, the scope (keep: the \
reader you checked for, or all writing when you checked for none; a new wording: all writing), \
and how many findings in this draft it changes (add_personal_row with write false). After the \
yes, add it with write true. Never add a row the writer did not confirm.\n",
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lists::{ChosenGuide, NamedPack};
    use silverplate_core::{Audience, Language, TermList};

    /// The prompt with no packs chosen by name configured, as every test before them saw it.
    fn golden_apple(loaded: &Loaded, readers: &[ReaderLayer]) -> String {
        super::golden_apple(loaded, readers, &[], Mode::Local)
    }

    fn named(id: &str, name: &str) -> NamedPack {
        NamedPack {
            id: id.into(),
            name: name.into(),
            dir: std::path::PathBuf::new(),
            register: false,
            language: None,
        }
    }

    fn named_in(id: &str, name: &str, register: bool, language: Option<Language>) -> NamedPack {
        NamedPack {
            register,
            language,
            ..named(id, name)
        }
    }

    #[test]
    fn registers_are_listed_when_none_is_chosen() {
        let l = loaded("term\n", &[], None);
        let packs = [
            named("story", "Story guide"),
            named_in("public", "공개 글", true, Some(Language::Korean)),
            named_in("engineering", "엔지니어링", true, None),
        ];
        let text = super::golden_apple(&l, &[], &packs, Mode::Local);
        assert!(
            text.contains(
                "\nRegisters (sentence endings for the kind of writing): public (공개 글), engineering (엔지니어링). No register is chosen, so sentence endings are not checked. Choose the one that fits this document, get the guidance again with `packs` set to its id, and pass the same id to the checks (`packs`, or `check --pack`).\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("Guides for one kind of document: story (Story guide)."),
            "{text}"
        );
    }

    #[test]
    fn no_register_line_once_one_is_chosen() {
        let mut l = loaded("term\n", &[], None);
        l.register = Some("public".into());
        l.chosen = vec![chosen("public", "공개 글", "P")];
        let packs = [
            named("story", "Story guide"),
            named_in("public", "공개 글", true, None),
        ];
        let text = super::golden_apple(&l, &[], &packs, Mode::Local);
        assert!(!text.contains("Registers (sentence endings"), "{text}");
        // only a register is chosen, so the other guides are still offered
        assert!(text.contains("Guides for one kind of document: story (Story guide)."), "{text}");
        assert!(!text.contains("document: story (Story guide), public"), "{text}");
    }

    #[test]
    fn an_english_guide_offers_only_english_or_neutral_packs() {
        let mut l = loaded("term\n", &[], None);
        l.language = Some(Language::English);
        let packs = [
            named_in("ko-story", "Korean story", false, Some(Language::Korean)),
            named_in("en-story", "English story", false, Some(Language::English)),
            named("any", "any"),
            named_in("public", "공개 글", true, Some(Language::Korean)),
        ];
        let text = super::golden_apple(&l, &[], &packs, Mode::Local);
        assert!(
            text.contains("Guides for one kind of document: en-story (English story), any."),
            "{text}"
        );
        assert!(!text.contains("ko-story"), "{text}");
        assert!(!text.contains("Registers (sentence endings"), "{text}");
    }

    fn chosen(id: &str, name: &str, text: &str) -> ChosenGuide {
        ChosenGuide {
            id: id.into(),
            name: name.into(),
            text: text.into(),
        }
    }

    #[test]
    fn no_named_packs_leaves_the_prompt_as_it_was() {
        let r = engineer("process-engineer", "P");
        for l in [
            loaded("term\n", &["G"], None),
            engineer_loaded("term\n", &["G"], r.clone()),
        ] {
            let text = super::golden_apple(&l, std::slice::from_ref(&r), &[], Mode::Local);
            assert!(!text.contains("## Guide for this document"), "{text}");
            assert!(!text.contains("Guides for one kind of document"), "{text}");
            assert!(warnings(&l).is_empty());
        }
    }

    #[test]
    fn a_chosen_pack_has_its_own_section_after_guidance() {
        let mut l = loaded(
            "term\n",
            &["G"],
            Some(layer("technology-leader", "technology leader")),
        );
        l.chosen = vec![chosen("story", "Story guide", "S")];
        let packs = [named("story", "Story guide")];
        let text = super::golden_apple(&l, &[], &packs, Mode::Local);
        let g = text
            .find("## Guidance\nG\n")
            .unwrap_or_else(|| panic!("{text}"));
        let s = text
            .find("\n## Guide for this document: Story guide (`story`)\nS\n")
            .unwrap_or_else(|| panic!("{text}"));
        let w = text.find("## Words").unwrap();
        assert!(g < s && s < w, "{text}");

        l.history = Some("- h".into());
        let text = super::golden_apple(&l, &[], &packs, Mode::Local);
        let s = text.find("## Guide for this document").unwrap();
        let h = text.find("## Correction history").unwrap();
        assert!(s < h, "{text}");
    }

    #[test]
    fn a_chosen_pack_over_its_budget_warns_and_does_not_count_toward_guidance() {
        let big = "x".repeat(7_999);
        let mut l = loaded("term\n", &[&big], None);
        l.chosen = vec![chosen("story", "Story guide", &"y".repeat(2_001))];
        assert_eq!(
            warnings(&l),
            vec![
                "the guide of pack `story` is 2001 characters, over its budget of 2000; shorten it"
                    .to_string()
            ]
        );
        l.chosen[0].text = "y".repeat(2_000);
        assert!(warnings(&l).is_empty());
        let text = super::golden_apple(&l, &[], &[named("story", "Story guide")], Mode::Local);
        assert!(!text.contains("## Warnings"), "{text}");
    }

    #[test]
    fn the_packs_are_listed_when_none_is_chosen() {
        let l = loaded("term\n", &[], None);
        let packs = [named("story", "Story guide"), named("mapping", "mapping")];
        let text = super::golden_apple(&l, &[], &packs, Mode::Local);
        let at = text
            .find("Guides for one kind of document: story (Story guide), mapping.")
            .unwrap_or_else(|| panic!("{text}"));
        assert!(at < text.find("## Words").unwrap(), "{text}");
        assert!(text.contains("writing_guide"), "{text}");
        assert!(text.contains("`packs`"), "{text}");

        let mut picked = loaded("term\n", &[], None);
        picked.chosen = vec![chosen("story", "Story guide", "S")];
        let text = super::golden_apple(&picked, &[], &packs, Mode::Local);
        assert!(!text.contains("Guides for one kind of document"), "{text}");
        let text = super::golden_apple(&l, &[], &[], Mode::Local);
        assert!(!text.contains("Guides for one kind of document"), "{text}");
    }

    fn loaded(csv: &str, guides: &[&str], reader: Option<ReaderLayer>) -> Loaded {
        Loaded {
            terms: TermList::from_csv("t", csv).unwrap(),
            greeting: None,
            farewell: None,
            guides: guides.iter().map(|g| g.to_string()).collect(),
            reader,
            history: None,
            audience: Audience::Management,
            chosen: Vec::new(),
            register: None,
            chosen_ids: Vec::new(),
            origins: std::collections::HashMap::new(),
            main_terms: None,
            language: None,
            warnings: Vec::new(),
            document_warnings: Vec::new(),
            config_dir: std::path::PathBuf::new(),
        }
    }

    fn layer(id: &str, name: &str) -> ReaderLayer {
        ReaderLayer {
            id: id.into(),
            name: name.into(),
            audience: Audience::Management,
        }
    }

    #[test]
    fn rows_render_by_action() {
        let l = loaded(
            "term,regex,gloss,action\n플릿,,전장비,replace\nBH-FDR,,다중 검정 보정,explain\n커밋,,,explain\nOutcome,,,keep\n주차 표기,\"W[0-9]{1,2}\",날짜나 월로,replace\n",
            &[],
            None,
        );
        let text = golden_apple(&l, &[]);
        let mut from = 0;
        for line in [
            "- 플릿 → 전장비",
            "- BH-FDR: explain at first use, e.g. \"다중 검정 보정(BH-FDR)\"",
            "- 커밋: explain at first use, as \"plain words(커밋)\"",
            "- Outcome: keep as written",
            "- 주차 표기 → 날짜나 월로",
        ] {
            let at = text[from..]
                .find(line)
                .unwrap_or_else(|| panic!("{line}\n{text}"));
            from += at + line.len();
        }
    }

    #[test]
    fn an_empty_replace_gloss_asks_for_a_rewrite() {
        let l = loaded("term,regex,gloss,action\n플릿,,,replace\n", &[], None);
        assert!(golden_apple(&l, &[]).contains("- 플릿 → (rewrite in plain words)"));
    }

    #[test]
    fn guides_come_first_and_the_section_is_omitted_without_them() {
        let l = loaded("term\n", &["A", "B"], None);
        assert!(golden_apple(&l, &[]).contains("## Guidance\nA\n\nB"));
        let l = loaded("term\n", &[], None);
        assert!(!golden_apple(&l, &[]).contains("## Guidance"));
    }

    #[test]
    fn a_reader_names_itself_and_the_check_step_uses_its_id() {
        let r = layer("semicon-leader", "semicon leader");
        let l = loaded("term\n", &[], Some(r.clone()));
        let text = golden_apple(&l, &[r]);
        let first = text.lines().next().unwrap();
        assert!(
            first.contains("reader: semicon leader (`semicon-leader`)"),
            "{first}"
        );
        assert!(text.contains(
            "\n1. Run check_text on the draft with document set to the draft's file name or \
title and reader \"semicon-leader\", and fix every finding.\n"
        ));
        assert!(!text.contains("Readers with their own words"));
    }

    #[test]
    fn the_check_step_names_the_document() {
        let l = loaded("term\n", &[], None);
        let text = golden_apple(&l, &[]);
        assert!(
            text.contains(
                "## Before you finish\n1. Run check_text on the draft with document set to the \
draft's file name or title, and fix every finding.\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn without_a_reader_the_known_readers_are_offered_above_the_words() {
        let l = loaded("term\n", &[], None);
        let text = golden_apple(
            &l,
            &[
                layer("it-reader", "it-reader"),
                layer("semicon-leader", "semicon leader"),
            ],
        );
        let at = text
            .find("Readers with their own words: it-reader (it-reader), semicon-leader (semicon leader).")
            .unwrap_or_else(|| panic!("{text}"));
        assert!(at < text.find("## Words").unwrap(), "{text}");
        assert!(text.contains("the general ones"), "{text}");
        assert!(text.contains("start this prompt again with `reader` set to"));
        assert!(text.contains("/mcp__silverplate__golden_apple <id>"));
        let none = golden_apple(&l, &[]);
        assert!(!none.contains("Readers with their own words"));
    }

    #[test]
    fn the_last_step_is_the_corrections_step() {
        let l = loaded("term\n", &[], None);
        let text = golden_apple(&l, &[]);
        let section = text.split("## Before you finish\n").nth(1).unwrap();
        assert!(section.ends_with(
            "3. If the writer disagrees with a finding (\"keep this word\", \"use X instead\"), \
propose one personal row and wait for a yes. Show the word, keep or the wording to use, the \
scope (keep: the reader you checked for, or all writing when you checked for none; a new \
wording: all writing), and how many findings in this draft it changes (add_personal_row with \
write false). After the yes, add it with write true. Never add a row the writer did not \
confirm.\n"
        ), "{section}");
    }

    #[test]
    fn the_reread_step_names_the_reader_or_an_executive() {
        let l = loaded("term\n", &[], None);
        let text = golden_apple(&l, &[]);
        assert!(text.contains("Reread the draft as an executive would, and fix any word"));
        assert!(!text.contains("as this reader would"));
        let r = layer("it-reader", "it-reader");
        let l = loaded("term\n", &[], Some(r.clone()));
        assert!(golden_apple(&l, &[r]).contains("Reread the draft as this reader would, and fix"));
    }

    #[test]
    fn warnings_are_listed_near_the_top() {
        let mut l = loaded("term\n", &["G"], None);
        l.warnings = vec!["w one".into(), "w two".into()];
        let text = golden_apple(&l, &[]);
        let w = text
            .find("## Warnings\n- w one\n- w two\n")
            .unwrap_or_else(|| panic!("{text}"));
        assert!(w < text.find("## Guidance").unwrap(), "{text}");
        let l = loaded("term\n", &[], None);
        assert!(!golden_apple(&l, &[]).contains("## Warnings"));
    }

    #[test]
    fn an_empty_word_list_says_so() {
        let empty = loaded("term\n", &[], None);
        let text = golden_apple(&empty, &[]);
        assert!(text.contains("## Words\nNo words are configured"), "{text}");
    }

    #[test]
    fn the_substance_rule_is_always_there() {
        let l = loaded("term\n", &[], None);
        assert!(golden_apple(&l, &[]).contains("Never trade a number that carries the argument"));
    }

    fn engineer(id: &str, name: &str) -> ReaderLayer {
        ReaderLayer {
            audience: Audience::Engineer,
            ..layer(id, name)
        }
    }

    fn engineer_loaded(csv: &str, guides: &[&str], reader: ReaderLayer) -> Loaded {
        Loaded {
            audience: Audience::Engineer,
            ..loaded(csv, guides, Some(reader))
        }
    }

    #[test]
    fn the_management_first_line_is_unchanged() {
        let l = loaded("term\n", &[], None);
        assert_eq!(
            golden_apple(&l, &[]).lines().next().unwrap(),
            "Write this report for management. Use the words below while you draft, not only afterwards."
        );
    }

    #[test]
    fn an_engineer_reader_gets_the_engineer_framing() {
        let r = engineer("process-engineer", "공정·설비 엔지니어");
        let l = engineer_loaded("term\n", &[], r.clone());
        assert_eq!(
            golden_apple(&l, &[r]).lines().next().unwrap(),
            "Write this document for an engineer reader \u{2014} reader: 공정·설비 엔지니어 (`process-engineer`). Use the words below while you draft, not only afterwards."
        );
    }

    #[test]
    fn an_engineer_prompt_never_says_management_or_executive() {
        let r = engineer("process-engineer", "공정·설비 엔지니어");
        let l = engineer_loaded(
            "term,regex,gloss,action\n플릿,,전장비,replace\n",
            &["G"],
            r.clone(),
        );
        let text = golden_apple(&l, &[r]).to_lowercase();
        assert!(!text.contains("management"), "{text}");
        assert!(!text.contains("executive"), "{text}");
    }

    #[test]
    fn engineer_readers_are_marked_when_offered() {
        let l = loaded("term\n", &[], None);
        let text = golden_apple(
            &l,
            &[
                layer("it-reader", "it-reader"),
                engineer("process-engineer", "공정·설비 엔지니어"),
            ],
        );
        assert!(
            text.contains(
                "Readers with their own words: it-reader (it-reader), process-engineer (공정·설비 엔지니어; engineer)."
            ),
            "{text}"
        );
        assert!(text.contains("the general ones, for management"), "{text}");
    }

    #[test]
    fn the_reader_history_comes_after_the_guidance() {
        let mut l = loaded(
            "term\nKPI\n",
            &["G"],
            Some(layer("technology-leader", "technology leader")),
        );
        l.history = Some("- 2026-11-11 · fixed".into());
        let text = golden_apple(&l, &[]);
        let g = text.find("## Guidance").unwrap();
        let h = text.find("## Correction history").unwrap();
        let w = text.find("## Words").unwrap();
        assert!(g < h && h < w, "{text}");
        assert!(text.contains("- 2026-11-11 · fixed"), "{text}");
    }

    #[test]
    fn no_history_section_without_a_history() {
        let l = loaded(
            "term\nKPI\n",
            &["G"],
            Some(layer("technology-leader", "technology leader")),
        );
        assert!(!golden_apple(&l, &[]).contains("## Correction history"));
    }

    #[test]
    fn a_long_history_warns_on_its_own_budget() {
        let mut l = loaded(
            "term\n",
            &[&"가".repeat(8_000)],
            Some(layer("technology-leader", "technology leader")),
        );
        l.history = Some("나".repeat(3_000));
        assert!(warnings(&l).is_empty(), "{:?}", warnings(&l));
        l.history = Some("나".repeat(3_001));
        assert_eq!(
            warnings(&l),
            vec![
                "the reader's history is 3001 characters, over the budget of 3000; move older lines out of it"
                    .to_string()
            ]
        );
    }

    #[test]
    fn guidance_over_the_budget_warns() {
        let l = loaded("term\n", &[&"가".repeat(8_000)], None);
        assert!(!golden_apple(&l, &[]).contains("## Warnings"));
        assert!(warnings(&l).is_empty());
        let l = loaded("term\n", &[&"가".repeat(8_001)], None);
        let line =
            "the guidance is 8001 characters, over the budget of 8000; shorten the guide texts";
        assert!(
            golden_apple(&l, &[]).contains(&format!("## Warnings\n- {line}\n")),
            "{}",
            golden_apple(&l, &[])
        );
        assert_eq!(warnings(&l), vec![line.to_string()]);
    }
}
