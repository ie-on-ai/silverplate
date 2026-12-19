//! The tools: their definitions for `tools/list`, and `tools/call`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use silverplate_core::{check, cli_view, Audience, Finding, Format, Language};

use super::{Mode, RpcError};
use crate::check::decode;
use crate::folders::Folders;
use crate::lists::{self, find_project_root, resolve_language, readers, ListOptions, Loaded};
use crate::output;
use crate::paths::{display_path, suffix};
use crate::personal::{self, PersonalRow, PersonalScope};
use crate::voice::{self, DraftInput, ScanOptions};
use crate::record::{self, CheckInput, Via};

/// The values `format` accepts; `txt` is plain text, read like Markdown.
const FORMATS: [&str; 5] = ["org", "md", "html", "txt", "json"];

/// Text or file input above this many bytes is refused (spec §6.6).
const MAX_INPUT: usize = 2 * 1024 * 1024;

/// What a tool found: findings in the CLI's once-per-line view, plus list warnings.
struct Checked {
    results: Vec<(String, Finding)>,
    warnings: Vec<String>,
}

fn output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "clean": {"type": "boolean"},
            "findings": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "file": {"type": "string"},
                        "where": {"type": ["integer", "string"]},
                        "kind": {"type": "string", "enum": ["replace", "unexplained", "markdown-leak", "markup"]},
                        "term": {"type": "string"},
                        "gloss": {"type": "string"},
                    },
                    "required": ["file", "where", "kind", "term", "gloss"],
                },
            },
            "warnings": {
                "type": "array",
                "items": {"type": "string"},
                "description": "Problems with the word lists, such as an unknown setting; \
    a clean result with warnings may not have checked every list.",
            },
        },
        "required": ["clean", "findings"],
    })
}

fn readers_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "readers": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {"type": "string"},
                        "name": {"type": "string"},
                        "audience": {"type": "string", "enum": ["management", "engineer"]},
                    },
                    "required": ["id", "name", "audience"],
                },
            },
            "warnings": {
                "type": "array",
                "items": {"type": "string"},
                "description": "Problems with the word lists, such as an old copy.",
            },
        },
        "required": ["readers"],
    })
}

fn guide_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "guide": {"type": "string"},
            "warnings": {
                "type": "array",
                "items": {"type": "string"},
                "description": "Problems with the word lists and the guidance length.",
            },
        },
        "required": ["guide", "warnings"],
    })
}

fn annotations(title: &str) -> Value {
    json!({
        "title": title,
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

/// Annotations of a tool that changes the writer's personal rows, on this computer only;
/// `destructive` when it takes a row away.
fn write_annotations(title: &str, destructive: bool) -> Value {
    json!({
        "title": title,
        "readOnlyHint": false,
        "destructiveHint": destructive,
        "idempotentHint": false,
        "openWorldHint": false,
    })
}

fn add_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "term": {"type": "string"},
            "kind": {"type": "string", "enum": ["keep", "replace", "explain"]},
            "scope": {"type": "string", "description": "`all`, `reader:<id>` or `pack:<id>`."},
            "pack": {
                "type": "object",
                "description": "The writer's own pack the row is for; `new` when the row makes it.",
                "properties": {
                    "id": {"type": "string"},
                    "name": {"type": "string"},
                    "new": {"type": "boolean"},
                },
                "required": ["id", "name", "new"],
            },
            "written": {"type": "boolean"},
            "path": {"type": "string"},
            "before": {"type": "integer", "description": "Findings of the term in the preview source now."},
            "after": {"type": "integer", "description": "Findings of the term in the preview source with the row."},
            "warnings": {"type": "array", "items": {"type": "string"}},
        },
        "required": ["term", "kind", "scope", "written"],
    })
}

fn list_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "rows": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "term": {"type": "string"},
                        "kind": {"type": "string", "enum": ["keep", "replace", "explain"]},
                        "use": {"type": ["string", "null"]},
                        "scope": {"type": "string"},
                        "source": {"type": "string"},
                    },
                    "required": ["term", "kind", "use", "scope", "source"],
                },
            },
        },
        "required": ["rows"],
    })
}

fn suggest_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "issue": {"type": "integer"},
            "url": {"type": "string"},
            "active": {
                "type": "boolean",
                "description": "False for an issue: a suggestion is not active until it is accepted. \
    True when a personal row was added instead.",
            },
            "path": {"type": "string", "description": "The file a personal row was added to."},
        },
        "required": ["active"],
    })
}

/// The `tools` array for `tools/list`.
/// The `packs` argument of `writing_guide` and of the `golden_apple` prompt.
pub(crate) const PACKS_DESCRIPTION: &str = "Comma-separated ids of packs chosen by name to add \
    (see the guidance text with no packs for the ids).";

/// The `document` argument of the check tools and of `add_personal_row`.
fn document_schema() -> Value {
    json!({
        "type": "string",
        "description": "A name for the document (a file name or a title), so checks of one draft \
    are counted as one document in the record and silverplate can tell what happened to each \
    finding: fixed, overridden or still there. Never the text of the draft.",
    })
}

/// The `model` argument of the local check tools.
fn model_schema() -> Value {
    json!({
        "type": "string",
        "description": "Your own model name, e.g. claude-opus-5-5; recorded with the check for the writer's report.",
    })
}

fn packs_schema() -> Value {
    json!({"type": "string", "description": PACKS_DESCRIPTION})
}

/// The `packs` argument of the local tools and of the local `golden_apple` prompt, which
/// take the writer's own packs too.
pub(crate) const LOCAL_PACKS_DESCRIPTION: &str = "Comma-separated ids of packs to add: packs \
    chosen by name, and the writer's own packs. Call list_packs to see both.";

fn local_packs_schema() -> Value {
    json!({"type": "string", "description": LOCAL_PACKS_DESCRIPTION})
}

const LIST_PACKS_DESCRIPTION: &str = "List the packs a check can name in packs: the packs chosen \
    by name in the word lists, and the writer's own packs with their names and row counts.";

const PACK_DESCRIPTION: &str = "Id of one of the writer's own packs, lowercase Latin letters, \
    digits and hyphens. A new id creates the pack with this row. Give reader, all or pack.";

const PACK_NAME_DESCRIPTION: &str = "The name the writer gave the pack, in any language; needed \
    only when the pack is new.";

const PREVIEW_PACKS_DESCRIPTION: &str = "Comma-separated ids of the packs the draft is checked \
    with, such as public, so the preview counts what that check finds. The row's own pack is \
    counted without being named.";

const NO_OWN_PACKS: &str = "You have no packs of your own yet.";

fn scan_voice_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "clusters_source": {"type": "string"},
            "summary": {
                "type": "object",
                "properties": {
                    "ko_docs": {"type": "integer"},
                    "en_docs": {"type": "integer"},
                    "skipped": {"type": "integer"},
                    "warnings": {"type": "array", "items": {"type": "string"}},
                },
                "required": ["ko_docs", "en_docs", "skipped", "warnings"],
            },
            "proposals": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "language": {"type": "string", "enum": ["ko", "en"]},
                        "cluster": {"type": "string"},
                        "preferred": {"type": "string"},
                        "term": {"type": "string"},
                        "regex": {"type": "string"},
                        "gloss": {"type": "string"},
                        "source": {"type": "string"},
                        "preferred_docs": {"type": "integer"},
                        "term_docs": {"type": "integer"},
                        "total_docs": {"type": "integer"},
                        "preferred_hits": {"type": "integer"},
                        "term_hits": {"type": "integer"},
                        "status": {"type": "string", "enum": ["proposed", "kept", "already_added", "covered"]},
                        "covered_by": {"type": ["string", "null"]},
                        "draft_hits": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "line": {"type": "integer"},
                                    "matched": {"type": "string"},
                                },
                                "required": ["line", "matched"],
                            },
                        },
                    },
                    "required": [
                        "language", "cluster", "preferred", "term", "regex", "gloss", "source",
                        "preferred_docs", "term_docs", "total_docs", "preferred_hits", "term_hits",
                        "status", "covered_by",
                    ],
                },
            },
        },
        "required": ["clusters_source", "summary", "proposals"],
    })
}

fn packs_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "packs": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {"type": "string"},
                        "name": {"type": "string"},
                        "own": {"type": "boolean", "description": "True for one of the writer's own packs."},
                        "language": {"type": ["string", "null"], "description": "`ko` or `en` for a pack of the word lists written for one language; null for both."},
                        "rows": {"type": "integer", "description": "The rows of one of the writer's own packs."},
                    },
                    "required": ["id", "name", "own"],
                },
            },
        },
        "required": ["packs"],
    })
}

/// The `language` argument of `writing_guide` and of the `golden_apple` prompt.
pub(crate) const LANGUAGE_DESCRIPTION: &str = "The language of the document: `ko` or `en`. \
    Without it, the folder's `language` in `.silverplate.toml`, then `ko`.";

/// The `language` argument of `check_text` and `check_file`.
const CHECK_LANGUAGE_DESCRIPTION: &str = "The language of the document: `ko` or `en`. Without it, \
    the folder's `language` in `.silverplate.toml`, then the language the text is written in.";

/// The `project_dir` argument of `writing_guide` and of the `golden_apple` prompt.
pub(crate) const GUIDE_PROJECT_DIR_DESCRIPTION: &str = "Absolute path of the folder the document \
    is in: its `.silverplate.toml` applies in full (`terms`, `packs`, `default_packs = false`, \
    `chosen_packs`, `language`), and so does its `.jargon-terms.csv`. A broken \
    `.silverplate.toml` fails the call.";

/// The language in a `language` argument: `ko` or `en`.
pub(crate) fn parse_language(value: Option<&str>) -> Result<Option<Language>, String> {
    match value {
        None => Ok(None),
        Some("ko") => Ok(Some(Language::Korean)),
        Some("en") => Ok(Some(Language::English)),
        Some(_) => Err("language must be ko or en".to_string()),
    }
}

/// The folder in a `project_dir` argument: an existing absolute path.
pub(crate) fn project_dir_arg(value: Option<&str>) -> Result<Option<PathBuf>, String> {
    value.map(existing_dir).transpose()
}

/// The ids in a `packs` argument: split on commas, trimmed, empties dropped, the first of
/// each repeat kept.
pub(crate) fn parse_pack_ids(value: Option<&str>) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for id in value.unwrap_or_default().split(',').map(str::trim) {
        if !id.is_empty() && !ids.iter().any(|seen| seen == id) {
            ids.push(id.to_string());
        }
    }
    ids
}

/// The hosted `check_text` description.
const HOSTED_CHECK_TEXT_DESCRIPTION: &str = "Check a draft (pasted text) for words and habits its \
    reader would stumble on, for a report to a manager; add the `public` pack for writing that \
    will be published. Returns each finding's line, kind, term and the plain wording to use. The \
    text is checked and dropped; nothing is kept.";

/// The hosted `language` argument of `check_text`.
const HOSTED_CHECK_LANGUAGE_DESCRIPTION: &str =
    "The language of the document: `ko` or `en`. Without it, the language the text is written in.";

/// The hosted `language` argument of `writing_guide` and of the prompt.
pub(crate) const HOSTED_GUIDE_LANGUAGE_DESCRIPTION: &str =
    "The language of the document: `ko` or `en`. Without it, `ko`.";

const HOSTED_WRITING_GUIDE_DESCRIPTION: &str = "The golden_apple prompt as a tool, for clients \
    that cannot show prompts: the writing guidance and the word list to draft with, for a report \
    to a manager. With no packs, it lists the packs chosen by name: when the document is of that \
    kind, call again with `packs` set.";

/// The hosted prompt's description.
pub(crate) const HOSTED_GOLDEN_APPLE_DESCRIPTION: &str = "Writing guidance and the word list, so \
    the draft uses fitting words from the start: for a report to a manager.";

/// The `format` argument of the check tools.
fn format_schema() -> Value {
    json!({
        "type": "string",
        "enum": FORMATS,
        "description": "How to read the input: org, md (Markdown), html, txt or json.",
    })
}

/// The tools of the hosted server: `check_text` and `writing_guide`, with no reader, folder,
/// document name or file.
fn hosted_definitions() -> Value {
    json!([
        {
            "name": "check_text",
            "title": "Check text for jargon",
            "description": HOSTED_CHECK_TEXT_DESCRIPTION,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": {"type": "string", "description": "The draft to check."},
                    "format": format_schema(),
                    "packs": packs_schema(),
                    "language": {"type": "string", "enum": ["ko", "en"], "description": HOSTED_CHECK_LANGUAGE_DESCRIPTION},
                },
                "required": ["text"],
                "additionalProperties": false,
            },
            "outputSchema": output_schema(),
            "annotations": annotations("Check text for jargon"),
        },
        {
            "name": "writing_guide",
            "title": "Get the writing guide",
            "description": HOSTED_WRITING_GUIDE_DESCRIPTION,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "packs": packs_schema(),
                    "language": {"type": "string", "enum": ["ko", "en"], "description": HOSTED_GUIDE_LANGUAGE_DESCRIPTION},
                },
                "additionalProperties": false,
            },
            "outputSchema": guide_output_schema(),
            "annotations": annotations("Get the writing guide"),
        },
    ])
}

pub(crate) fn definitions(mode: Mode, folders: &Folders) -> Value {
    if mode == Mode::Hosted {
        return hosted_definitions();
    }
    let mut tools = local_definitions();
    if let (false, Some(list)) = (offers_suggestions(folders), tools.as_array_mut()) {
        list.retain(|tool| tool["name"] != "suggest_term");
    }
    tools
}

/// Whether `suggest_term` is offered. With a lists folder there are no people to send a word
/// to, and a tool that says it sends one would claim what the program never does; the
/// writer's own row is `add_personal_row`.
pub(crate) fn offers_suggestions(folders: &Folders) -> bool {
    folders.lists.is_none()
}

fn local_definitions() -> Value {
    let format = format_schema();
    let reader = json!({
        "type": "string",
        "description": "Id of a reader whose word layer is added, to report for that reader. \
    Call list_readers to see the ids.",
    });
    json!([
        {
            "name": "check_text",
            "title": "Check text for jargon",
            "description": "Check a draft (pasted text) for jargon its reader would stumble on: \
    management by default, or the reader named with `reader`. Returns each finding's line, kind, term and the plain wording to use.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": {"type": "string", "description": "The draft to check."},
                    "format": format.clone(),
                    "reader": reader.clone(),
                    "project_dir": {
                        "type": "string",
                        "description": "Absolute path of a folder whose .silverplate.toml and \
    .jargon-terms.csv are added to the default word lists; its `chosen_packs` and `language` apply.",
                    },
                    "packs": local_packs_schema(),
                    "language": {"type": "string", "enum": ["ko", "en"], "description": CHECK_LANGUAGE_DESCRIPTION},
                    "document": document_schema(),
                    "model": model_schema(),
                },
                "required": ["text"],
                "additionalProperties": false,
            },
            "outputSchema": output_schema(),
            "annotations": annotations("Check text for jargon"),
        },
        {
            "name": "check_file",
            "title": "Check a file for jargon",
            "description": "Check a file on this computer (absolute path; org, Markdown, HTML, \
    text or JSON) for jargon its reader would stumble on: management by default, or the reader \
    named with `reader`. Uses the word lists of the \
    folder the file sits in.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Absolute path of the file."},
                    "format": format,
                    "reader": reader,
                    "packs": local_packs_schema(),
                    "language": {"type": "string", "enum": ["ko", "en"], "description": CHECK_LANGUAGE_DESCRIPTION},
                    "document": document_schema(),
                    "model": model_schema(),
                },
                "required": ["path"],
                "additionalProperties": false,
            },
            "outputSchema": output_schema(),
            "annotations": annotations("Check a file for jargon"),
        },
        {
            "name": "list_readers",
            "title": "List the configured readers",
            "description": "List the readers (id, display name and audience) whose word layers the \
    check tools accept as `reader`.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false,
            },
            "outputSchema": readers_output_schema(),
            "annotations": annotations("List the configured readers"),
        },
        {
            "name": "writing_guide",
            "title": "Get the writing guide",
            "description": "The golden_apple prompt as a tool, for clients that cannot show \
    prompts: the writing guidance and the word list to draft a report with, for management or \
    for the named reader. With no reader, the text also lists the readers that have their own \
    words: when the document is for one of them, call this tool again with `reader` set. With no \
    packs, it lists the packs chosen by name: when the document is of that kind, call again with \
    `packs` set.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "reader": reader,
                    "packs": local_packs_schema(),
                    "language": {"type": "string", "enum": ["ko", "en"], "description": LANGUAGE_DESCRIPTION},
                    "project_dir": {"type": "string", "description": GUIDE_PROJECT_DIR_DESCRIPTION},
                },
                "additionalProperties": false,
            },
            "outputSchema": guide_output_schema(),
            "annotations": annotations("Get the writing guide"),
        },
        {
            "name": "suggest_term",
            "title": "Suggest a word for the lists",
            "description": "Send a word suggestion to the people who keep the word lists, as an \
    issue they review. Suggest only when a colleague says a word is hard for their reader, or when \
    you had to explain a word to write the draft. Ask the colleague before sending. With a packs \
    repo configured, it never changes the active lists: the word stays inactive until the suggestion is accepted. \
    With no packs repo configured on this computer, it adds a personal row instead, live at once, \
    so ask the writer first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "word": {"type": "string", "description": "The word or phrase."},
                    "kind": {
                        "type": "string",
                        "enum": ["replace", "explain", "keep"],
                        "description": "replace: use plainer words; explain: keep it but explain it at first use; keep: the word is fine.",
                    },
                    "plain": {"type": "string", "description": "The plain wording (needed when kind is replace)."},
                    "sentence": {"type": "string", "description": "A sentence where the word came up, without names or confidential details."},
                    "reader": {"type": "string", "description": "Id of the reader the word is hard for. Call list_readers to see the ids."},
                    "layer": {"type": "string", "description": "Where the word belongs: a default pack of the word lists (its folder name in config.toml), or reader."},
                    "suggested_by": {"type": "string", "description": "Who suggests it."},
                },
                "required": ["word", "kind", "sentence"],
                "additionalProperties": false,
            },
            "outputSchema": suggest_output_schema(),
            "annotations": {
                "title": "Suggest a word for the lists",
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": true,
            },
        },
        {
            "name": "add_personal_row",
            "title": "Add a personal row",
            "description": "Add a personal row: the writer's own correction, live at once for the \
    scope given. Only after the writer said yes to the row you showed them. Preview first with write false.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "term": {"type": "string", "description": "The term, as the finding names it."},
                    "regex": {"type": "string", "description": "Optional regular expression for matching inflected forms (such as from scan_voice). Checked for safety before previewing or saving."},
                    "kind": {
                        "type": "string",
                        "enum": ["keep", "replace", "explain"],
                        "description": "keep: the word is fine; replace: say `plain` instead; explain: explain it at first use.",
                    },
                    "plain": {"type": "string", "description": "The wording to use instead (needed when kind is replace)."},
                    "reader": {"type": "string", "description": "Id of the one reader the row is for. Give reader, all or pack."},
                    "all": {"type": "boolean", "description": "true: the row is for all writing. Give reader, all or pack."},
                    "pack": {"type": "string", "description": PACK_DESCRIPTION},
                    "pack_name": {"type": "string", "description": PACK_NAME_DESCRIPTION},
                    "sentence": {"type": "string", "description": "The sentence the row answers; kept in the local record only."},
                    "document": document_schema(),
                    "preview_path": {"type": "string", "description": "Absolute path of a file to count the row's effect in."},
                    "preview_text": {"type": "string", "description": "Text to count the row's effect in."},
                    "packs": {"type": "string", "description": PREVIEW_PACKS_DESCRIPTION},
                    "format": format.clone(),
                    "write": {"type": "boolean", "description": "true: add the row. Default false: only the preview is shown and nothing is written."},
                },
                "required": ["term", "kind"],
                "additionalProperties": false,
            },
            "outputSchema": add_output_schema(),
            "annotations": write_annotations("Add a personal row", false),
        },
        {
            "name": "list_personal_rows",
            "title": "List the personal rows",
            "description": "List the writer's personal rows: the term, what it does, who it is for \
    and when it was added. With `reader`, only that reader's rows; with `pack`, only the rows of that pack of the writer's own.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "reader": reader.clone(),
                    "pack": {"type": "string", "description": "Id of one of the writer's own packs. Call list_packs to see the ids."},
                },
                "additionalProperties": false,
            },
            "outputSchema": list_output_schema(),
            "annotations": annotations("List the personal rows"),
        },
        {
            "name": "remove_personal_row",
            "title": "Remove a personal row",
            "description": "Remove one personal row, when the writer asks to take a correction back.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "term": {"type": "string", "description": "The term of the row."},
                    "reader": {"type": "string", "description": "Id of the reader the row is for. Give reader, all or pack."},
                    "all": {"type": "boolean", "description": "true: the row is for all writing. Give reader, all or pack."},
                    "pack": {"type": "string", "description": "Id of the writer's own pack the row is in. Taking its last row removes the pack. Give reader, all or pack."},
                },
                "required": ["term"],
                "additionalProperties": false,
            },
            "annotations": write_annotations("Remove a personal row", true),
        },
        {
            "name": "record_summary",
            "title": "Summarize the record",
            "description": "What happened to the findings: per pack and rule, how many fired, were \
    fixed, were overridden or are still there. No text of any draft is kept.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "since": {"type": "string", "description": "The first day to count, YYYY-MM-DD. Without it, the whole record."},
                },
                "additionalProperties": false,
            },
            "annotations": annotations("Summarize the record"),
        },
        {
            "name": "list_packs",
            "title": "List the packs",
            "description": LIST_PACKS_DESCRIPTION,
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false,
            },
            "outputSchema": packs_output_schema(),
            "annotations": annotations("List the packs"),
        },
        {
            "name": "scan_voice",
            "title": "Scan past writing for your voice",
            "description": "Scan past documents or folders on this computer to find words the writer uses consistently instead of common formal/AI substitutes. Read-only: returns ranked proposals and optional hits on a current draft; call add_personal_row only after the writer approves each row.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "paths": {
                        "type": "array",
                        "items": {"type": "string"},
                        "minItems": 1,
                        "description": "Absolute paths to files or folders of the writer's past documents.",
                    },
                    "language": {
                        "type": "string",
                        "enum": ["ko", "en"],
                        "description": "Restrict the scan to Korean (`ko`) or English (`en`).",
                    },
                    "min_docs": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Minimum number of documents where the preferred word must appear.",
                    },
                    "draft": {
                        "type": "string",
                        "description": "Optional current draft text to highlight matching proposals in (mutually exclusive with `draft_path`).",
                    },
                    "draft_path": {
                        "type": "string",
                        "description": "Absolute path to a current draft file to highlight matching proposals in (mutually exclusive with `draft`).",
                    },
                    "format": format.clone(),
                    "pack": {
                        "type": "string",
                        "description": "Optional personal pack id to check kept or already-added status against.",
                    },
                },
                "required": ["paths"],
                "additionalProperties": false,
            },
            "outputSchema": scan_voice_output_schema(),
            "annotations": annotations("Scan past writing for your voice"),
        },
    ])
}

/// Runs one tool. An unknown tool, or arguments that are not an object, is a
/// protocol error. Everything else that goes wrong, including a missing, unknown or
/// mistyped argument, is a tool error (`isError`) the model can read and correct,
/// as MCP 2025-11-25 asks for input validation errors.
pub(crate) fn call(
    name: &str,
    arguments: &Value,
    folders: &Folders,
    state_dir: &Path,
    mode: Mode,
) -> Result<Value, RpcError> {
    let Some(arguments) = arguments.as_object() else {
        return Err(RpcError::new(-32602, "arguments must be an object"));
    };
    if mode == Mode::Hosted && !matches!(name, "check_text" | "writing_guide") {
        return Err(RpcError::new(-32602, format!("unknown tool: {name}")));
    }
    if name == "suggest_term" && !offers_suggestions(folders) {
        return Err(RpcError::new(-32602, format!("unknown tool: {name}")));
    }
    let outcome = match name {
        "check_text" => string_args(
            name,
            arguments,
            match mode {
                Mode::Local => {
                    &["text", "format", "project_dir", "reader", "packs", "language", "document", "model"][..]
                }
                // Hosted mode accepts `model` and ignores it: it records nothing.
                Mode::Hosted => &["text", "format", "packs", "language", "model"][..],
            },
            Some("text"),
        )
        .and_then(|args| check_text(&args, folders, state_dir, mode)),
        "check_file" => string_args(
            name,
            arguments,
            &["path", "format", "reader", "packs", "language", "document", "model"],
            Some("path"),
        )
        .and_then(|args| check_file(&args, folders, state_dir)),
        "list_readers" => {
            return Ok(match string_args(name, arguments, &[], None) {
                Ok(_) => list_readers(folders),
                Err(message) => tool_error(&message),
            })
        }
        "writing_guide" => {
            let allowed: &[&str] = match mode {
                Mode::Local => &["reader", "packs", "language", "project_dir"],
                Mode::Hosted => &["packs", "language"],
            };
            return Ok(
                match string_args(name, arguments, allowed, None).and_then(|args| {
                    let language = parse_language(args.get("language").copied())?;
                    let project_dir = project_dir_arg(args.get("project_dir").copied())?;
                    Ok((args, language, project_dir))
                }) {
                    Ok((args, language, project_dir)) => writing_guide(
                        args.get("reader").copied(),
                        &parse_pack_ids(args.get("packs").copied()),
                        language,
                        project_dir,
                        folders,
                        mode,
                    ),
                    Err(message) => tool_error(&message),
                },
            )
        }
        "suggest_term" => {
            let allowed = [
                "word",
                "kind",
                "plain",
                "sentence",
                "reader",
                "layer",
                "suggested_by",
            ];
            return Ok(match string_args(name, arguments, &allowed, Some("word")) {
                Ok(args) => suggest_term(&args, folders, state_dir),
                Err(message) => tool_error(&message),
            });
        }
        "add_personal_row" => {
            return Ok(into_result(add_personal_row(arguments, folders, state_dir)));
        }
        "list_personal_rows" => {
            return Ok(into_result(list_personal_rows(arguments, folders)));
        }
        "remove_personal_row" => {
            return Ok(into_result(remove_personal_row(
                arguments, folders, state_dir,
            )));
        }
        "record_summary" => {
            return Ok(into_result(record_summary(arguments, folders, state_dir)));
        }
        "list_packs" => {
            return Ok(into_result(list_packs(arguments, folders)));
        }
        "scan_voice" => {
            return Ok(into_result(scan_voice(arguments, folders)));
        }
        _ => return Err(RpcError::new(-32602, format!("unknown tool: {name}"))),
    };
    Ok(match outcome {
        Ok(checked) => success(&checked),
        Err(message) => tool_error(&message),
    })
}

/// A tool's result, or its error as a tool error.
fn into_result(outcome: Result<Value, String>) -> Value {
    outcome.unwrap_or_else(|message| tool_error(&message))
}

fn tool_error(message: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": message}],
        "isError": true,
    })
}

/// The `golden_apple` prompt's text, with its list warnings.
fn writing_guide(
    reader: Option<&str>,
    packs: &[String],
    language: Option<Language>,
    project_dir: Option<PathBuf>,
    folders: &Folders,
    mode: Mode,
) -> Value {
    match super::guide(folders, project_dir, reader, packs, language, mode) {
        Ok(guide) => json!({
            "content": [{"type": "text", "text": guide.text}],
            "structuredContent": {"guide": guide.text, "warnings": guide.warnings},
        }),
        Err(message) => tool_error(&message),
    }
}

/// Sends a suggestion as an issue. Never touches the copy or a list; the
/// copy is read only to check the reader id.
fn suggest_term(args: &HashMap<&str, &str>, folders: &Folders, state_dir: &Path) -> Value {
    // With no packs repo there is nobody to send it to: the word becomes a personal row.
    // The same with a lists folder: its lists are not a packs repo's, and nothing is sent.
    if !folders.sends_suggestions(&|key| std::env::var(key).ok()) {
        return into_result(suggest_personal_row(args, folders, state_dir));
    }
    match send_suggestion(args, folders) {
        Ok(issue) => {
            let text = format!(
                "Suggestion sent as issue #{}: {}. The word is not active until a maintainer of the packs repo accepts it.",
                issue.iid, issue.url
            );
            json!({
                "content": [{"type": "text", "text": text}],
                "structuredContent": {"issue": issue.iid, "url": issue.url, "active": false},
            })
        }
        Err(message) => tool_error(&message),
    }
}

/// `suggest_term` with no packs repo: the suggestion is a personal row, live at once.
fn suggest_personal_row(
    args: &HashMap<&str, &str>,
    folders: &Folders,
    state_dir: &Path,
) -> Result<Value, String> {
    use crate::remote::suggestion::{validate, Kind, Suggestion};
    let required = |key: &str| {
        args.get(key)
            .copied()
            .ok_or_else(|| format!("missing argument: {key}"))
    };
    let kind_name = required("kind")?;
    let kind = Kind::from_name(kind_name).ok_or_else(|| {
        format!("kind must be one of replace, explain, keep (got \"{kind_name}\")")
    })?;
    let opt = |key: &str| args.get(key).map(|v| v.to_string());
    let suggestion = Suggestion {
        word: required("word")?.to_string(),
        kind,
        plain: opt("plain"),
        sentence: required("sentence")?.to_string(),
        reader: opt("reader"),
        layer: opt("layer"),
        suggested_by: opt("suggested_by"),
    };
    validate(&suggestion)?;
    let scope = match suggestion.reader.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        Some(id) => {
            personal::check_reader(id, folders)?;
            PersonalScope::Reader(id.to_string())
        }
        None => PersonalScope::All,
    };
    let by = suggestion
        .suggested_by
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .unwrap_or("personal");
    let row = PersonalRow {
        term: personal::normalize_term(&suggestion.word)?,
        regex: None,
        kind: personal::parse_kind(kind.as_str(), suggestion.plain.as_deref())?,
        scope,
        source: personal::source(by),
    };
    let mut warnings = Vec::new();
    let entry = personal::add_entry(&row, None, Some(suggestion.sentence.clone()));
    let added = change_rows(state_dir, &entry, &mut warnings, || {
        personal::add(&folders.personal_dir(), state_dir, &row, None)
    })?;
    let mut text = format!(
        "Added a personal row, live now: {} ({}) in {}. No packs repo is configured on this \
computer, so nothing was sent.",
        personal::describe(&row),
        row.scope,
        added.path.display()
    );
    append_warnings(&mut text, &warnings);
    let mut structured = json!({"active": true, "path": added.path.display().to_string()});
    if !warnings.is_empty() {
        structured["warnings"] = json!(warnings);
    }
    Ok(json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": structured,
    }))
}

fn send_suggestion(
    args: &HashMap<&str, &str>,
    folders: &Folders,
) -> Result<crate::remote::gitlab::Issue, String> {
    use crate::remote::suggestion::{body, title, validate, Kind, Suggestion};
    let required = |key: &str| {
        args.get(key)
            .copied()
            .ok_or_else(|| format!("missing argument: {key}"))
    };
    let kind_name = required("kind")?;
    let kind = Kind::from_name(kind_name).ok_or_else(|| {
        format!("kind must be one of replace, explain, keep (got \"{kind_name}\")")
    })?;
    let opt = |key: &str| args.get(key).map(|v| v.to_string());
    let suggestion = Suggestion {
        word: required("word")?.to_string(),
        kind,
        plain: opt("plain"),
        sentence: required("sentence")?.to_string(),
        reader: opt("reader"),
        layer: opt("layer"),
        suggested_by: opt("suggested_by"),
    };
    validate(&suggestion)?;
    if let Some(id) = suggestion.reader.as_deref().map(str::trim) {
        if !id.is_empty() {
            check_suggested_reader(id, folders)?;
        }
    }
    if let Some(layer) = suggestion.layer.as_deref().map(str::trim) {
        if !layer.is_empty() {
            check_layer(layer, folders)?;
        }
    }
    crate::remote::create_issue(&title(&suggestion), &body(&suggestion), "suggestion")
}

/// The reader must exist in the copy the checks read, or nobody could review it.
fn check_suggested_reader(id: &str, folders: &Folders) -> Result<(), String> {
    let (dir, _) = folders
        .lists_dir()
        .map_err(|e| format!("Not sent: {e}. Nothing was saved."))?;
    let known = readers(&dir).map_err(|e| format!("Not sent: {e}"))?;
    if known.iter().any(|r| r.id == id) {
        return Ok(());
    }
    Err(if known.is_empty() {
        format!("unknown reader `{id}`; no readers are configured")
    } else {
        let ids: Vec<&str> = known.iter().map(|r| r.id.as_str()).collect();
        format!("unknown reader `{id}`; known readers: {}", ids.join(", "))
    })
}

/// The layer must be a default pack of the copy the checks read, or `reader`.
fn check_layer(layer: &str, folders: &Folders) -> Result<(), String> {
    let (dir, _) = folders
        .lists_dir()
        .map_err(|e| format!("Not sent: {e}. Nothing was saved."))?;
    let mut known = crate::lists::default_pack_ids(&dir).map_err(|e| format!("Not sent: {e}"))?;
    known.push("reader".to_string());
    if known.iter().any(|k| k == layer) {
        return Ok(());
    }
    Err(format!(
        "unknown layer `{layer}`; known layers: {}",
        known.join(", ")
    ))
}

fn list_readers(folders: &Folders) -> Value {
    let (dir, warnings) = match folders.lists_dir() {
        Ok(resolved) => resolved,
        Err(e) => return tool_error(&e.to_string()),
    };
    let found = match readers(&dir) {
        Ok(found) => found,
        Err(e) => return tool_error(&e.to_string()),
    };
    let mut text = if found.is_empty() {
        "no readers configured".to_string()
    } else {
        found
            .iter()
            .map(|r| match r.audience {
                Audience::Engineer => format!("{} \u{2014} {} (engineer)", r.id, r.name),
                Audience::Management => format!("{} \u{2014} {}", r.id, r.name),
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    for warning in &warnings {
        text.push_str(&format!("\nwarning: {warning}"));
    }
    let list: Vec<Value> = found
        .iter()
        .map(|r| json!({"id": r.id, "name": r.name, "audience": r.audience.as_str()}))
        .collect();
    let mut structured = json!({"readers": list});
    // Only when there is one, so a local folder's reply is what it always was.
    if !warnings.is_empty() {
        structured["warnings"] = json!(warnings);
    }
    json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": structured,
    })
}

/// The arguments as strings, checked against the schema: only the listed keys,
/// every value a string, the required key (if any) present. A `null` value counts as
/// absent, since some clients send `null` for an optional argument left out.
pub(crate) fn string_args<'a>(
    tool: &str,
    arguments: &'a serde_json::Map<String, Value>,
    allowed: &[&str],
    required: Option<&str>,
) -> Result<HashMap<&'a str, &'a str>, String> {
    let mut args = HashMap::new();
    for (key, value) in arguments {
        if !allowed.contains(&key.as_str()) {
            return Err(format!(
                "unknown argument: {key} ({tool} takes {})",
                allowed.join(", ")
            ));
        }
        if value.is_null() {
            continue;
        }
        let Some(text) = value.as_str() else {
            return Err(format!("{key} must be a string"));
        };
        args.insert(key.as_str(), text);
    }
    if let Some(required) = required {
        if !args.contains_key(required) {
            return Err(format!("missing argument: {required}"));
        }
    }
    Ok(args)
}

fn check_text(
    args: &HashMap<&str, &str>,
    folders: &Folders,
    state_dir: &Path,
    mode: Mode,
) -> Result<Checked, String> {
    let text = args["text"];
    if text.len() > MAX_INPUT {
        return Err(format!("<text>: larger than 2 MB ({} bytes)", text.len()));
    }
    let format = parse_format(args.get("format").copied(), Format::Markdown)?;
    let given = parse_language(args.get("language").copied())?;
    let project_dir = project_dir_arg(args.get("project_dir").copied())?;
    let text = decode("<text>", text.as_bytes().to_vec())?;
    let language = resolve_language(given, project_dir.as_deref(), &text, format)
        .map_err(|e| e.named("<text>"))?;
    let loaded = load_lists(
        folders,
        project_dir,
        args.get("reader").copied(),
        &parse_pack_ids(args.get("packs").copied()),
        Some(language),
        mode,
    )?;
    let doc = args.get("document").map(|d| record::doc_key_for_name(d));
    let enabled = mode == Mode::Local;
    let model = args.get("model").map(|m| m.to_string());
    run("<text>", &text, format, loaded, Recording { state_dir, doc, enabled, model })
}

fn check_file(
    args: &HashMap<&str, &str>,
    folders: &Folders,
    state_dir: &Path,
) -> Result<Checked, String> {
    let path = args["path"];
    if !Path::new(path).is_absolute() {
        return Err(format!("{path}: the path must be absolute"));
    }
    let format = parse_format(
        args.get("format").copied(),
        Format::from_suffix(&suffix(path)),
    )?;
    let given = parse_language(args.get("language").copied())?;
    let (name, text, project_dir) = read_file(path)?;
    let language = resolve_language(given, project_dir.as_deref(), &text, format)
        .map_err(|e| e.named(&name))?;
    let loaded = load_lists(
        folders,
        project_dir,
        args.get("reader").copied(),
        &parse_pack_ids(args.get("packs").copied()),
        Some(language),
        Mode::Local,
    )?;
    let doc = Some(match args.get("document") {
        Some(document) => record::doc_key_for_name(document),
        None => record::doc_key_for_path(Path::new(path)),
    });
    let model = args.get("model").map(|m| m.to_string());
    run(&name, &text, format, loaded, Recording { state_dir, doc, enabled: true, model })
}

/// A file's display name, text, and the folder whose `.silverplate.toml` applies to it.
fn read_file(path: &str) -> Result<(String, String, Option<PathBuf>), String> {
    let name = display_path(path);
    let meta = std::fs::metadata(path).map_err(|e| format!("{name}: {e}"))?;
    if meta.is_dir() {
        return Err(format!("{name}: is a folder, not a file"));
    }
    // A pipe, a device or /dev/stdin could block, never end, or read the
    // server's own message stream.
    if !meta.is_file() {
        return Err(format!("{name}: not a regular file"));
    }
    if meta.len() > MAX_INPUT as u64 {
        return Err(format!("{name}: larger than 2 MB ({} bytes)", meta.len()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{name}: {e}"))?;
    let text = decode(&name, bytes)?;
    // Resolve `..` and links first: walking up the path's text from
    // `a/other/../plain` would visit `a/other`, a folder the file is not in.
    let project_dir = Path::new(path)
        .parent()
        .and_then(|dir| crate::lists::canonical(dir).ok())
        .and_then(|dir| find_project_root(&dir));
    Ok((name, text, project_dir))
}

/// `format` as the CLI's `--format` reads it, or `default` when absent.
fn parse_format(value: Option<&str>, default: Format) -> Result<Format, String> {
    match value {
        None => Ok(default),
        Some(name) => Format::from_name(name)
            .ok_or_else(|| format!("{name}: unknown format (use org, md, html, txt or json)")),
    }
}

fn existing_dir(dir: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(dir);
    if !path.is_absolute() {
        return Err(format!("{dir}: project_dir must be an absolute path"));
    }
    if !path.is_dir() {
        return Err(format!("{dir}: project_dir is not a folder"));
    }
    Ok(path)
}

/// The lists, reloaded on every call so an edited list is picked up at once. `packs` are
/// the ids chosen by name. `language` limits the packs loaded to that language.
pub(crate) fn load_lists(
    folders: &Folders,
    project_dir: Option<PathBuf>,
    reader: Option<&str>,
    packs: &[String],
    language: Option<Language>,
    mode: Mode,
) -> Result<Loaded, String> {
    if mode == Mode::Hosted {
        // Nothing from the environment or a folder: the lists of the config as installed.
        // The hosted server's folders are its config folder alone (`Folders::local`).
        let config_dir = &folders.user;
        return crate::lists::load(&ListOptions {
            config_dir: config_dir.to_path_buf(),
            project_dir: None,
            default_packs: true,
            extra_terms: Vec::new(),
            reader: None,
            packs: packs.to_vec(),
            language,
            personal_dir: None,
        })
        .map_err(|e| {
            let message = e.to_string();
            // A caller's unknown pack names the server's config file when it has no pack chosen
            // by name; a caller of the public server is not told where its files are. Other
            // errors are the config's own, which `serve` finds before it starts (see
            // `hosted_config_problem`), and keep their paths for the operator.
            if message.starts_with("unknown pack") {
                let file = config_dir.join("config.toml").display().to_string();
                message.replace(&file, "this server's packs")
            } else {
                message
            }
        });
    }
    folders
        .load(ListOptions {
            // Set by `Folders::load`.
            config_dir: PathBuf::new(),
            project_dir,
            default_packs: true,
            extra_terms: Vec::new(),
            reader: reader.map(str::to_string),
            packs: packs.to_vec(),
            language,
            personal_dir: Some(folders.personal_dir()),
        })
        .map_err(|e| e.to_string())
}

/// Where a check is recorded, and under which document key.
struct Recording<'a> {
    state_dir: &'a Path,
    doc: Option<String>,
    /// False in hosted mode, whatever `SILVERPLATE_RECORD` says.
    enabled: bool,
    /// The `model` argument; `model_from` falls back to `SILVERPLATE_MODEL`.
    model: Option<String>,
}

fn run(
    name: &str,
    text: &str,
    format: Format,
    loaded: Loaded,
    recording: Recording,
) -> Result<Checked, String> {
    let found = check(text, format, &loaded.terms).map_err(|e| format!("{name}: {e}"))?;
    let mut warnings = loaded.warnings.clone();
    if recording.enabled && record::enabled() {
        let input = CheckInput {
            via: Via::Mcp,
            doc: recording.doc,
            text,
            format,
            loaded: &loaded,
            findings: &found,
            model: record::model_from(recording.model.as_deref()),
        };
        // The record never changes the check's result; a failure is a warning.
        if let Err(e) = record::record_check(recording.state_dir, &input) {
            warnings.push(format!("record: {e}; the check result is unchanged"));
        }
    }
    Ok(Checked {
        results: cli_view(&found)
            .map(|f| (name.to_string(), f.clone()))
            .collect(),
        warnings,
    })
}

fn success(checked: &Checked) -> Value {
    let mut text = if checked.results.is_empty() {
        "clean: no listed jargon found\n".to_string()
    } else {
        output::text(&checked.results)
    };
    for warning in &checked.warnings {
        text.push_str(&format!("warning: {warning}\n"));
    }
    let findings: Vec<Value> = checked
        .results
        .iter()
        .map(|(path, finding)| output::finding_json(path, finding))
        .collect();
    json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": {
            "clean": findings.is_empty(),
            "findings": findings,
            "warnings": checked.warnings,
        },
    })
}

// ---- personal rows and the record -------------------------------------------

/// Runs `change`, a write of personal rows, with `entry` as its record line (see
/// `record::record_row_change`); a record that cannot be written becomes a warning.
fn change_rows<T>(
    state_dir: &Path,
    entry: &record::Entry,
    warnings: &mut Vec<String>,
    change: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let (changed, failed) = record::record_row_change(state_dir, record::enabled(), entry, change);
    if let Some(e) = failed {
        warnings.push(format!("record: {e}; the row change still happened"));
    }
    changed
}

fn append_warnings(text: &mut String, warnings: &[String]) {
    for warning in warnings {
        text.push_str(&format!("\nwarning: {warning}"));
    }
}

/// The arguments with the boolean ones taken out: `string_args` takes the rest. A `null` is
/// absent, and `false` is the same as absent.
fn take_flags(
    arguments: &serde_json::Map<String, Value>,
    flags: &[&'static str],
) -> Result<(serde_json::Map<String, Value>, Vec<&'static str>), String> {
    let mut rest = arguments.clone();
    let mut set = Vec::new();
    for &flag in flags {
        match rest.remove(flag) {
            None | Some(Value::Null) | Some(Value::Bool(false)) => {}
            Some(Value::Bool(true)) => set.push(flag),
            Some(_) => return Err(format!("{flag} must be a boolean")),
        }
    }
    Ok((rest, set))
}

/// The scope of a row: the one reader, all writing, or one of the writer's own packs;
/// exactly one of them. A pack's id is checked by the caller, which knows whether the pack
/// must exist.
fn scope_arg(
    args: &HashMap<&str, &str>,
    all: bool,
    folders: &Folders,
) -> Result<PersonalScope, String> {
    match (args.get("reader"), all, args.get("pack")) {
        (Some(id), false, None) => {
            personal::check_reader(id, folders)?;
            Ok(PersonalScope::Reader(id.to_string()))
        }
        (None, true, None) => Ok(PersonalScope::All),
        (None, false, Some(id)) => Ok(PersonalScope::Pack(id.to_string())),
        _ => Err("give reader, all or pack".to_string()),
    }
}

/// `id` must be one of the writer's own packs.
fn check_own_pack(id: &str, folders: &Folders) -> Result<(), String> {
    let own = lists::own_packs(&folders.own_packs_dir()).map_err(|e| e.to_string())?;
    if own.iter().any(|p| p.id == id) {
        return Ok(());
    }
    Err(if own.is_empty() {
        format!("unknown pack `{id}`; you have no packs of your own yet")
    } else {
        let ids: Vec<&str> = own.iter().map(|p| p.id.as_str()).collect();
        format!("unknown pack `{id}`; your own packs: {}", ids.join(", "))
    })
}

/// What a row would change in `preview_path` or `preview_text`: its name and the counts.
fn preview_source(
    args: &HashMap<&str, &str>,
    row: &PersonalRow,
    folders: &Folders,
) -> Result<Option<(String, personal::Preview)>, String> {
    let (name, text, format, project_dir) =
        match (args.get("preview_path"), args.get("preview_text")) {
            (None, None) => return Ok(None),
            (Some(_), Some(_)) => return Err("give preview_path or preview_text, not both".into()),
            (Some(path), None) => {
                if !Path::new(path).is_absolute() {
                    return Err(format!("{path}: the path must be absolute"));
                }
                let format = parse_format(
                    args.get("format").copied(),
                    Format::from_suffix(&suffix(path)),
                )?;
                let (name, text, project_dir) = read_file(path)?;
                (name, text, format, project_dir)
            }
            (None, Some(text)) => {
                if text.len() > MAX_INPUT {
                    return Err(format!("<text>: larger than 2 MB ({} bytes)", text.len()));
                }
                let format = parse_format(args.get("format").copied(), Format::Markdown)?;
                let text = decode("<text>", text.as_bytes().to_vec())?;
                ("<text>".to_string(), text, format, None)
            }
        };
    let language = resolve_language(None, project_dir.as_deref(), &text, format)
        .map_err(|e| e.named(&name).to_string())?;
    let packs = parse_pack_ids(args.get("packs").copied());
    let preview =
        personal::preview(folders, row, &text, format, language, project_dir, &packs)?;
    Ok(Some((name, preview)))
}

fn add_personal_row(
    arguments: &serde_json::Map<String, Value>,
    folders: &Folders,
    state_dir: &Path,
) -> Result<Value, String> {
    let tool = "add_personal_row";
    let (rest, flags) = take_flags(arguments, &["all", "write"])?;
    let allowed = [
        "term",
        "regex",
        "kind",
        "plain",
        "reader",
        "pack",
        "pack_name",
        "sentence",
        "document",
        "preview_path",
        "preview_text",
        "packs",
        "format",
    ];
    let args = string_args(tool, &rest, &allowed, Some("term"))?;
    let kind_name = args.get("kind").ok_or("missing argument: kind")?;
    let scope = scope_arg(&args, flags.contains(&"all"), folders)?;
    let pack_name = args.get("pack_name").copied();
    // The writer's own pack the row is for, checked before anything is counted or written.
    let pack = match &scope {
        PersonalScope::Pack(id) => Some((id.clone(), personal::pack_for_new_row(id, pack_name, folders)?)),
        _ if pack_name.is_some() => {
            return Err("pack_name goes with pack: give the id of the pack too".into());
        }
        _ => None,
    };
    let row = PersonalRow {
        term: personal::normalize_term(args["term"])?,
        regex: personal::normalize_regex(args.get("regex").copied())?,
        kind: personal::parse_kind(kind_name, args.get("plain").copied())?,
        scope,
        source: personal::source("personal"),
    };
    personal::check_row(&row)?;
    let write = flags.contains(&"write");
    let preview = preview_source(&args, &row, folders)?;
    if !write && preview.is_none() {
        return Err("give preview_path or preview_text to preview, or write: true to add".into());
    }
    let (kind, _) = personal::kind_parts(&row.kind);
    let mut structured = json!({
        "term": row.term,
        "kind": kind,
        "scope": row.scope.as_record(),
        "written": write,
    });
    if let Some((id, target)) = &pack {
        structured["pack"] = json!({"id": id, "name": target.name, "new": target.new});
    }
    let mut lines = Vec::new();
    if let Some((name, p)) = &preview {
        let mut line = personal::preview_message(&row, name, p);
        if let Some((id, target)) = &pack {
            line.push_str(&format!(" for your pack `{id}` (\"{}\")", target.name));
            if target.new {
                line.push_str("; the pack does not exist yet, and adding this row creates it");
            }
        }
        lines.push(line);
        structured["before"] = json!(p.before);
        structured["after"] = json!(p.after);
    }
    if write {
        let mut warnings = Vec::new();
        let doc = args.get("document").map(|d| personal::document_key(d, state_dir));
        let sentence = args.get("sentence").map(|s| s.to_string());
        let entry = personal::add_entry(&row, doc, sentence);
        let added = change_rows(state_dir, &entry, &mut warnings, || {
            personal::add(&folders.personal_dir(), state_dir, &row, pack_name)
        })?;
        lines.push(personal::added_message(&row, &added));
        structured["path"] = json!(added.path.display().to_string());
        if pack.is_some() {
            // What the write did, which another writer's change may have decided.
            structured["pack"]["new"] = json!(added.created_pack);
        }
        for warning in &warnings {
            lines.push(format!("warning: {warning}"));
        }
        if !warnings.is_empty() {
            structured["warnings"] = json!(warnings);
        }
    }
    Ok(json!({
        "content": [{"type": "text", "text": lines.join("\n")}],
        "structuredContent": structured,
    }))
}

fn list_personal_rows(
    arguments: &serde_json::Map<String, Value>,
    folders: &Folders,
) -> Result<Value, String> {
    let args = string_args("list_personal_rows", arguments, &["reader", "pack"], None)?;
    let dir = folders.personal_dir();
    let only = match (args.get("reader"), args.get("pack")) {
        (Some(_), Some(_)) => return Err("give reader or pack, not both".into()),
        (Some(id), None) => {
            personal::check_reader(id, folders)?;
            Some(PersonalScope::Reader(id.to_string()))
        }
        (None, Some(id)) => {
            check_own_pack(id, folders)?;
            Some(PersonalScope::Pack(id.to_string()))
        }
        (None, None) => None,
    };
    let mut rows = personal::list(&dir)?;
    if let Some(scope) = only {
        rows.retain(|r| r.scope == scope);
    }
    let text = if rows.is_empty() {
        personal::none_yet(&dir)
    } else {
        rows.iter()
            .map(personal::listing)
            .collect::<Vec<_>>()
            .join("\n")
    };
    // Never the sentence: it is in the local record only.
    let listed: Vec<Value> = rows
        .iter()
        .map(|row| {
            let (kind, use_words) = personal::kind_parts(&row.kind);
            json!({
                "term": row.term,
                "kind": kind,
                "use": use_words,
                "scope": row.scope.as_record(),
                "source": row.source,
            })
        })
        .collect();
    Ok(json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": {"rows": listed},
    }))
}

fn remove_personal_row(
    arguments: &serde_json::Map<String, Value>,
    folders: &Folders,
    state_dir: &Path,
) -> Result<Value, String> {
    let (rest, flags) = take_flags(arguments, &["all"])?;
    let args = string_args(
        "remove_personal_row",
        &rest,
        &["term", "reader", "pack"],
        Some("term"),
    )?;
    let term = personal::normalize_term(args["term"])?;
    let term = term.as_str();
    let scope = scope_arg(&args, flags.contains(&"all"), folders)?;
    if let PersonalScope::Pack(id) = &scope {
        check_own_pack(id, folders)?;
    }
    let mut warnings = Vec::new();
    let entry = personal::remove_entry(term, &scope);
    let removed = change_rows(state_dir, &entry, &mut warnings, || {
        personal::remove(&folders.personal_dir(), state_dir, term, &scope)
    })?;
    let path = removed.path;
    let mut text = format!("removed from {}: {term}", path.display());
    let mut structured = json!({"term": term, "scope": scope.as_record(), "path": path.display().to_string()});
    if let (PersonalScope::Pack(id), true) = (&scope, removed.pack_removed) {
        text.push_str(&format!("; your pack `{id}` had no rows left and was removed"));
        structured["pack_removed"] = json!(true);
    }
    append_warnings(&mut text, &warnings);
    if !warnings.is_empty() {
        structured["warnings"] = json!(warnings);
    }
    Ok(json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": structured,
    }))
}

/// The packs a check can name: those chosen by name in the word lists, then the writer's own.
fn list_packs(
    arguments: &serde_json::Map<String, Value>,
    folders: &Folders,
) -> Result<Value, String> {
    string_args("list_packs", arguments, &[], None)?;
    let (dir, _) = folders.lists_dir().map_err(|e| e.to_string())?;
    let named = lists::named_packs(&dir).map_err(|e| e.to_string())?;
    let own = lists::own_packs(&folders.own_packs_dir()).map_err(|e| e.to_string())?;
    let rows = personal::list(&folders.personal_dir())?;
    let mut packs = Vec::new();
    let mut lines = Vec::new();
    if named.is_empty() {
        lines.push("The word lists have no packs chosen by name.".to_string());
    } else {
        lines.push("Packs chosen by name:".to_string());
    }
    for pack in &named {
        lines.push(format!("{} — {}", pack.id, pack.name));
        packs.push(json!({
            "id": pack.id,
            "name": pack.name,
            "own": false,
            "language": pack.language.map(|l| l.code()),
        }));
    }
    if own.is_empty() {
        lines.push(NO_OWN_PACKS.to_string());
    } else {
        lines.push("Your own packs:".to_string());
    }
    for pack in &own {
        let scope = PersonalScope::Pack(pack.id.clone());
        let count = rows.iter().filter(|r| r.scope == scope).count();
        let unit = if count == 1 { "row" } else { "rows" };
        lines.push(format!("{} — {} ({count} {unit})", pack.id, pack.name));
        packs.push(json!({"id": pack.id, "name": pack.name, "own": true, "rows": count}));
    }
    Ok(json!({
        "content": [{"type": "text", "text": lines.join("\n")}],
        "structuredContent": {"packs": packs},
    }))
}

fn scan_voice(
    arguments: &serde_json::Map<String, Value>,
    folders: &Folders,
) -> Result<Value, String> {
    let allowed = ["paths", "language", "min_docs", "draft", "draft_path", "format", "pack"];
    for key in arguments.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!(
                "unknown argument: {key} (scan_voice takes {})",
                allowed.join(", ")
            ));
        }
    }
    let paths_val = arguments
        .get("paths")
        .and_then(Value::as_array)
        .ok_or("missing or invalid argument: paths must be a non-empty array of strings")?;
    if paths_val.is_empty() {
        return Err("paths must be a non-empty array of absolute paths".to_string());
    }
    let mut paths = Vec::with_capacity(paths_val.len());
    for entry in paths_val {
        let p = entry
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("each item in paths must be a non-empty string")?;
        if !Path::new(p).is_absolute() {
            return Err(format!("{p}: the path must be absolute"));
        }
        paths.push(PathBuf::from(p));
    }
    let str_opt = |key: &str| -> Result<Option<&str>, String> {
        match arguments.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v
                .as_str()
                .map(Some)
                .ok_or_else(|| format!("{key} must be a string")),
        }
    };
    let language = parse_language(str_opt("language")?)?;
    let min_docs = match arguments.get("min_docs") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = v
                .as_u64()
                .filter(|&n| n >= 1)
                .ok_or("min_docs must be an integer >= 1")?;
            Some(usize::try_from(n).map_err(|_| "min_docs is too large".to_string())?)
        }
    };
    let pack = str_opt("pack")?.map(|s| s.to_string());
    let format_opt = str_opt("format")?;
    let draft = match (str_opt("draft")?, str_opt("draft_path")?) {
        (None, None) => None,
        (Some(_), Some(_)) => return Err("give draft or draft_path, not both".to_string()),
        (Some(text), None) => {
            if text.len() > voice::MAX_INPUT {
                return Err(format!("<text>: larger than 2 MB ({} bytes)", text.len()));
            }
            let format = parse_format(format_opt, Format::Markdown)?;
            let text = decode("<text>", text.as_bytes().to_vec())?;
            Some(DraftInput { text, format })
        }
        (None, Some(path)) => {
            if !Path::new(path).is_absolute() {
                return Err(format!("{path}: the path must be absolute"));
            }
            let format = parse_format(format_opt, Format::from_suffix(&suffix(path)))?;
            let (_, text, _) = read_file(path)?;
            Some(DraftInput { text, format })
        }
    };
    let res = voice::scan(&ScanOptions {
        paths,
        language,
        min_docs,
        clusters_file: None,
        draft,
        pack,
        folders: folders.clone(),
    })?;
    Ok(json!({
        "content": [{"type": "text", "text": voice::format_text(&res)}],
        "structuredContent": serde_json::to_value(&res).map_err(|e| e.to_string())?,
    }))
}

fn record_summary(
    arguments: &serde_json::Map<String, Value>,
    folders: &Folders,
    state_dir: &Path,
) -> Result<Value, String> {
    let args = string_args("record_summary", arguments, &["since"], None)?;
    let since = args
        .get("since")
        .map(|s| {
            s.parse::<jiff::civil::Date>()
                .map_err(|_| format!("since must be a date, YYYY-MM-DD (got \"{s}\")"))
        })
        .transpose()?;
    if let Some(message) = crate::summary::no_record(state_dir) {
        return Ok(json!({"content": [{"type": "text", "text": message}]}));
    }
    let (entries, unparsed) = record::read_all(state_dir).map_err(|e| format!("record: {e}"))?;
    let mut notes = Vec::new();
    if unparsed > 0 {
        notes.push(crate::summary::unparsed_message(unparsed));
    }
    let summary = match load_lists(folders, None, None, &[], None, Mode::Local) {
        Ok(current) => crate::summary::summarize(&entries, since, &current),
        Err(e) => {
            notes.push(format!("the lists could not be loaded: {e}"));
            crate::summary::summarize_with(&entries, since, None)
        }
    };
    let mut text = crate::summary::text(&summary);
    for note in &notes {
        text.push_str(&format!("{note}\n"));
    }
    Ok(json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": serde_json::to_value(&summary).map_err(|e| e.to_string())?,
    }))
}
