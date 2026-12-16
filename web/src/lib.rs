//! The engine and the free packs as one WebAssembly module, for the check box on the website: the
//! visitor's text is checked inside their browser and never leaves it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use serde_json::{json, Value};
use silverplate_core::{
    check, cli_view, detect_language, Audience, Finding, Format, Kind, Language, TermList, Where,
};

// `PACKS`, written by build.rs from the config folder.
include!(concat!(env!("OUT_DIR"), "/packs.rs"));

/// The rows for documents in one language, and the pack each row came from.
struct Lists {
    terms: TermList,
    /// The pack id of each row, by its lowercased term.
    groups: HashMap<String, &'static str>,
}

thread_local! {
    /// The lists of each language, built on first use.
    static LISTS: RefCell<HashMap<Language, Rc<Lists>>> = RefCell::new(HashMap::new());
}

/// Loads the packs as the command line loads its default packs: in order, leaving out a pack
/// written for the other language, each list cut to the management reader and laid over the
/// rows before it. A later pack's row takes the word's group, as it takes its place in the list.
fn load(language: Language) -> Result<Lists, String> {
    let mut lists = Lists { terms: TermList::new(), groups: HashMap::new() };
    for &(id, written_for, csvs) in PACKS {
        if written_for.is_some_and(|l| l != language) {
            continue;
        }
        for csv in csvs {
            let list = TermList::from_csv(&format!("packs/{id}"), csv)
                .map_err(|e| e.to_string())?
                .for_audience(Audience::Management);
            for row in list.iter() {
                lists.groups.insert(row.term.to_ascii_lowercase(), id);
            }
            lists.terms.overlay(list);
        }
    }
    Ok(lists)
}

fn lists_for(language: Language) -> Result<Rc<Lists>, String> {
    LISTS.with(|cache| {
        if let Some(lists) = cache.borrow().get(&language) {
            return Ok(Rc::clone(lists));
        }
        let lists = Rc::new(load(language)?);
        cache.borrow_mut().insert(language, Rc::clone(&lists));
        Ok(lists)
    })
}

/// Checks `text` as Markdown for a management reader, in the language it is written in.
/// Returns `{"language", "findings"}`, each finding with its place as UTF-16 offsets (what a
/// JavaScript string counts), or `{"error"}`.
pub fn run(text: &str) -> Value {
    findings(text).unwrap_or_else(|e| json!({ "error": e }))
}

fn findings(text: &str) -> Result<Value, String> {
    let format = Format::Markdown;
    let language = detect_language(text, format).map_err(|e| e.to_string())?;
    let lists = lists_for(language)?;
    let found = check(text, format, &lists.terms).map_err(|e| e.to_string())?;
    let shown: Vec<&Finding> = cli_view(&found).collect();
    let bytes = shown.iter().filter_map(|f| f.span.clone()).flat_map(|s| [s.start, s.end]);
    let utf16 = utf16_offsets(text, bytes.collect())?;
    let findings = shown
        .iter()
        .map(|f| {
            let group = match f.kind {
                Kind::Markup | Kind::MarkdownLeak => "markup",
                Kind::Replace | Kind::Unexplained => lists
                    .groups
                    .get(&f.term.to_ascii_lowercase())
                    .copied()
                    .ok_or_else(|| format!("{}: no pack holds this row", f.term))?,
            };
            let location = match &f.location {
                Where::Line(n) => json!(n),
                Where::Pointer(p) => json!(p),
            };
            Ok(json!({
                "where": location,
                "kind": f.kind.as_str(),
                "term": f.term,
                "gloss": f.gloss,
                "group": group,
                "start": f.span.as_ref().map(|s| utf16[&s.start]),
                "end": f.span.as_ref().map(|s| utf16[&s.end]),
            }))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(json!({ "language": language.code(), "findings": findings }))
}

/// The UTF-16 offset of each byte offset in `bytes`, counted in one pass over `text`.
fn utf16_offsets(text: &str, mut bytes: Vec<usize>) -> Result<HashMap<usize, usize>, String> {
    bytes.sort_unstable();
    bytes.dedup();
    let mut offsets = HashMap::with_capacity(bytes.len());
    let (mut at, mut units) = (0, 0);
    for b in bytes {
        let part = text.get(at..b).ok_or_else(|| format!("byte {b} is not a place in the text"))?;
        units += part.encode_utf16().count();
        offsets.insert(b, units);
        at = b;
    }
    Ok(offsets)
}

thread_local! {
    /// The JSON of the last `sp_check`, read at `sp_result`.
    static RESULT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Room for `len` bytes; the page writes the text there.
#[no_mangle]
pub extern "C" fn sp_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// Gives back what `sp_alloc(cap)` returned.
///
/// # Safety
/// `ptr` and `cap` must come from one `sp_alloc` call, and `ptr` must not be freed twice.
#[no_mangle]
pub unsafe extern "C" fn sp_free(ptr: *mut u8, cap: usize) {
    drop(Vec::from_raw_parts(ptr, 0, cap));
}

/// Checks the UTF-8 text at `ptr`, and returns the length of the JSON of `run`, which
/// `sp_result` points to until the next check.
///
/// # Safety
/// `ptr` must point to `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn sp_check(ptr: *const u8, len: usize) -> usize {
    let bytes = std::slice::from_raw_parts(ptr, len);
    let value = match std::str::from_utf8(bytes) {
        Ok(text) => run(text),
        Err(_) => json!({ "error": "the text is not UTF-8" }),
    };
    let json = value.to_string().into_bytes();
    RESULT.with(|r| {
        let len = json.len();
        *r.borrow_mut() = json;
        len
    })
}

/// Where the JSON of the last `sp_check` starts.
#[no_mangle]
pub extern "C" fn sp_result() -> *const u8 {
    RESULT.with(|r| r.borrow().as_ptr())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_korean_row_is_found_with_its_pack_as_group() {
        let v = run("금번 보고입니다.\n");
        assert_eq!(v["language"], "ko");
        let f = &v["findings"][0];
        assert_eq!((f["term"].as_str(), f["kind"].as_str(), f["group"].as_str()), (Some("금번"), Some("replace"), Some("example-ko")));
        assert_eq!((f["start"].as_u64(), f["end"].as_u64(), f["where"].as_u64()), (Some(0), Some(2), Some(1)));
    }

    #[test]
    fn an_english_text_uses_only_english_rows() {
        let v = run("Let us touch base on the plan.\n");
        assert_eq!(v["language"], "en");
        assert_eq!(v["findings"][0]["group"], "example-en");
    }

    #[test]
    fn offsets_count_utf16_units_not_bytes() {
        let v = run("😀 가나 금번\n");
        assert_eq!((v["findings"][0]["start"].as_u64(), v["findings"][0]["end"].as_u64()), (Some(6), Some(8)));
    }

    #[test]
    fn a_repeat_in_the_same_unit_is_shown_once() {
        assert_eq!(run("금번 금번\n")["findings"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn markup_findings_belong_to_the_markup_group() {
        let v = run("불량률은 **0.8%**로 내려갔습니다.\n");
        let f = v["findings"].as_array().unwrap().iter().find(|f| f["kind"] == "markup").expect("a markup finding");
        assert_eq!(f["group"], "markup");
    }

    #[test]
    fn empty_text_has_no_findings() {
        assert_eq!(run(""), serde_json::json!({"language": "ko", "findings": []}));
    }

    #[test]
    fn sp_check_returns_the_json_of_run() {
        let text = "금번\n";
        let ptr = sp_alloc(text.len());
        let v: serde_json::Value = unsafe {
            std::ptr::copy_nonoverlapping(text.as_ptr(), ptr, text.len());
            let len = sp_check(ptr, text.len());
            let json = std::slice::from_raw_parts(sp_result(), len);
            let v = serde_json::from_slice(json).expect("the result is JSON");
            sp_free(ptr, text.len());
            v
        };
        assert_eq!(v, run(text));
    }
}
