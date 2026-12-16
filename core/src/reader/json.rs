//! JSON: every string value is one prose unit, located by pointer. A port of
//! Python's `_json_strings`.

use serde_json::Value;

use super::{Read, Reader, Unit, UnitKind};
use crate::finding::{CheckError, Where};
use crate::mapped::MappedText;
use crate::prose::to_prose;

const SKIP_KEYS: [&str; 15] = [
    "url",
    "urls",
    "href",
    "id",
    "key",
    "source_id",
    "path",
    "file",
    "slug",
    "checked_at",
    "published_at",
    "date",
    "kind",
    "section",
    "locator",
];

/// Python's pointers: no RFC 6901 escaping, and a top-level string is at "".
fn strings(value: &Value, pointer: &str, units: &mut Vec<Unit>) {
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                if !SKIP_KEYS.contains(&key.as_str()) {
                    strings(item, &format!("{pointer}/{key}"), units);
                }
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                strings(item, &format!("{pointer}/{index}"), units);
            }
        }
        Value::String(text) => {
            let raw = MappedText::new(text, 0);
            units.push(Unit {
                location: Where::Pointer(pointer.to_string()),
                kind: UnitKind::Prose,
                prose: to_prose(&raw),
                raw,
                located: false,
            });
        }
        _ => {}
    }
}

pub(crate) struct JsonReader;

impl Reader for JsonReader {
    fn read(&self, text: &str) -> Result<Read, CheckError> {
        let value: Value = serde_json::from_str(text).map_err(|e| CheckError(e.to_string()))?;
        let mut units = Vec::new();
        strings(&value, "", &mut units);
        Ok(Read { units, unclosed_off: None })
    }
}

#[cfg(test)]
mod tests {
    use crate::{check, cli_view, Format, TermList};

    fn list() -> TermList {
        TermList::from_csv(
            "test",
            "term,regex,gloss,action\nBH-FDR,,다중 검정 보정,explain\n플릿,플릿|함대,전장비,replace\n커밋,,,explain\n",
        )
        .unwrap()
    }
    fn shown(text: &str) -> Vec<String> {
        let found = check(text, Format::Json, &list()).unwrap();
        cli_view(&found)
            .map(|f| format!("{} {} {}", f.location, f.kind.as_str(), f.term))
            .collect()
    }

    #[test]
    fn duplicate_keys_keep_pythons_order() {
        assert_eq!(
            shown(r#"{"b": "BH-FDR", "a": "플릿", "b": "커밋"}"#),
            ["/b unexplained 커밋", "/a replace 플릿"]
        );
    }
    #[test]
    fn a_top_level_string_is_at_the_empty_pointer() {
        assert_eq!(shown(r#""플릿""#), [" replace 플릿"]);
    }
    #[test]
    fn a_skipped_keys_whole_subtree_is_skipped() {
        assert_eq!(shown(r#"{"id": {"a": "플릿"}}"#), Vec::<String>::new());
        assert_eq!(
            shown(r#"{"id": {"a": "플릿"}, "x": {"key": ["플릿", {"z": "플릿"}], "b": "플릿"}}"#),
            ["/x/b replace 플릿"]
        );
    }
    #[test]
    fn bad_json_is_an_error() {
        assert!(check("{", Format::Json, &list()).is_err());
    }
    #[test]
    fn json_findings_have_no_span() {
        let found = check(r#"{"a": "플릿"}"#, Format::Json, &list()).unwrap();
        assert_eq!(found.len(), 1);
        assert!(found.iter().all(|f| f.span.is_none()));
    }
}
