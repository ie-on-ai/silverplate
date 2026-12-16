//! The body of a word-suggestion issue: a fixed, versioned, readable format
//! that a later review helper can parse back.
//!
//! Values are single-line and cannot close the fence, so a value can neither
//! start a GitLab quick action (a line starting with `/`) nor escape the block.

const MARKER: &str = "<!-- silverplate-suggestion v1 -->";
const FENCE: &str = "```";
const CLOSING: &str = "Not active until accepted: a maintainer of the packs repo commits the row and closes this issue with the label accepted (or rejected).";

/// What the suggestion asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Replace,
    Explain,
    Keep,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Replace => "replace",
            Kind::Explain => "explain",
            Kind::Keep => "keep",
        }
    }

    pub fn from_name(name: &str) -> Option<Kind> {
        match name {
            "replace" => Some(Kind::Replace),
            "explain" => Some(Kind::Explain),
            "keep" => Some(Kind::Keep),
            _ => None,
        }
    }
}

/// One word suggestion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub word: String,
    pub kind: Kind,
    pub plain: Option<String>,
    pub sentence: String,
    pub reader: Option<String>,
    pub layer: Option<String>,
    pub suggested_by: Option<String>,
}

fn count(s: &str) -> usize {
    s.chars().count()
}

fn present(o: &Option<String>) -> Option<&str> {
    o.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// Checks the limits; the error names the field.
pub fn validate(s: &Suggestion) -> Result<(), String> {
    if s.word.trim().is_empty() {
        return Err("word is required".to_string());
    }
    if count(&s.word) > 200 {
        return Err("word is too long (at most 200 characters)".to_string());
    }
    if s.sentence.trim().is_empty() {
        return Err("sentence is required".to_string());
    }
    if count(&s.sentence) > 2000 {
        return Err("sentence is too long (at most 2000 characters)".to_string());
    }
    let others = [
        ("plain", &s.plain),
        ("reader", &s.reader),
        ("layer", &s.layer),
        ("suggested_by", &s.suggested_by),
    ];
    for (name, value) in others {
        if value.as_deref().is_some_and(|v| count(v) > 500) {
            return Err(format!("{name} is too long (at most 500 characters)"));
        }
    }
    if s.kind == Kind::Replace && present(&s.plain).is_none() {
        return Err("plain is required when kind is replace".to_string());
    }
    Ok(())
}

/// One line: whitespace runs become one space, fences become `'''`.
fn one_line(v: &str) -> String {
    let collapsed = v.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(collapsed.len());
    let mut run = 0;
    for c in collapsed.chars() {
        if c == '`' {
            run += 1;
            continue;
        }
        flush_ticks(&mut out, run);
        run = 0;
        out.push(c);
    }
    flush_ticks(&mut out, run);
    out
}

fn flush_ticks(out: &mut String, run: usize) {
    if run >= 3 {
        out.push_str("'''");
    } else {
        out.push_str(&"`".repeat(run));
    }
}

/// The issue title: `suggestion: {word} ({kind})`, one line, at most 200 chars.
pub fn title(s: &Suggestion) -> String {
    let t = format!("suggestion: {} ({})", one_line(&s.word), s.kind.as_str());
    t.chars().take(200).collect()
}

/// The issue body in the versioned format.
pub fn body(s: &Suggestion) -> String {
    let opt = |o: &Option<String>| o.as_deref().map(one_line).unwrap_or_default();
    format!(
        "{MARKER}\n{FENCE}text\nword: {}\nkind: {}\nplain: {}\nsentence: {}\nreader: {}\nlayer: {}\nsuggested-by: {}\n{FENCE}\n{CLOSING}\n",
        one_line(&s.word),
        s.kind.as_str(),
        opt(&s.plain),
        one_line(&s.sentence),
        opt(&s.reader),
        opt(&s.layer),
        opt(&s.suggested_by),
    )
}

/// Reads a body written by [`body`] back.
// Nothing in the binary reads a suggestion back yet; the unit tests pin the format.
#[allow(dead_code)]
pub fn parse_body(text: &str) -> Result<Suggestion, String> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some(MARKER) {
        return Err(format!("not a suggestion: the first line is not {MARKER}"));
    }
    let mut in_block = false;
    let mut fields: Vec<(&str, &str)> = Vec::new();
    for line in lines {
        if line.starts_with(FENCE) {
            if in_block {
                break;
            }
            in_block = true;
        } else if in_block {
            if let Some((k, v)) = line.split_once(':') {
                fields.push((k.trim(), v.trim()));
            }
        }
    }
    if !in_block {
        return Err("no fenced block found".to_string());
    }
    let get = |name: &str| {
        fields
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| *v)
            .unwrap_or("")
    };
    let opt = |name: &str| Some(get(name)).filter(|v| !v.is_empty()).map(String::from);
    let kind = Kind::from_name(get("kind"))
        .ok_or_else(|| format!("kind is not replace, explain or keep: \"{}\"", get("kind")))?;
    Ok(Suggestion {
        word: get("word").to_string(),
        kind,
        plain: opt("plain"),
        sentence: get("sentence").to_string(),
        reader: opt("reader"),
        layer: opt("layer"),
        suggested_by: opt("suggested-by"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> Suggestion {
        Suggestion {
            word: "latency".into(),
            kind: Kind::Replace,
            plain: Some("delay".into()),
            sentence: "The latency was low.".into(),
            reader: Some("executive".into()),
            layer: Some("base".into()),
            suggested_by: Some("colleague".into()),
        }
    }

    fn bare() -> Suggestion {
        Suggestion {
            word: "gate".into(),
            kind: Kind::Keep,
            plain: None,
            sentence: "The gate is open.".into(),
            reader: None,
            layer: None,
            suggested_by: None,
        }
    }

    #[test]
    fn a_body_parses_back_to_the_same_suggestion() {
        for s in [full(), bare()] {
            assert_eq!(parse_body(&body(&s)).unwrap(), s);
        }
        let korean = Suggestion {
            word: "지연시간".into(),
            ..full()
        };
        assert_eq!(parse_body(&body(&korean)).unwrap(), korean);
    }

    #[test]
    fn newlines_and_fences_cannot_escape_the_block() {
        let s = Suggestion {
            sentence: "/close\n```\n@all".into(),
            ..bare()
        };
        let b = body(&s);
        assert!(!b.lines().any(|l| l.starts_with('/')));
        assert_eq!(b.lines().filter(|l| l.starts_with("```")).count(), 2);
        assert_eq!(parse_body(&b).unwrap().sentence, "/close ''' @all");
    }

    #[test]
    fn validation_names_the_field() {
        let err = |s: Suggestion| validate(&s).unwrap_err();
        assert!(validate(&full()).is_ok());
        assert!(validate(&bare()).is_ok());
        assert!(err(Suggestion {
            word: String::new(),
            ..full()
        })
        .contains("word"));
        assert!(err(Suggestion {
            word: "a".repeat(201),
            ..full()
        })
        .contains("word"));
        assert!(err(Suggestion {
            sentence: " ".into(),
            ..full()
        })
        .contains("sentence"));
        // The layer is checked against the packs in use, when the suggestion is sent.
        assert!(validate(&Suggestion {
            layer: Some("x".into()),
            ..full()
        })
        .is_ok());
        assert!(err(Suggestion {
            plain: None,
            ..full()
        })
        .contains("plain"));
        assert!(err(Suggestion {
            reader: Some("a".repeat(501)),
            ..full()
        })
        .contains("reader"));
        let long_korean = Suggestion {
            word: "가".repeat(200),
            ..full()
        };
        assert!(validate(&long_korean).is_ok());
    }

    #[test]
    fn the_title_is_short_and_one_line() {
        let s = Suggestion {
            word: format!("a\n{}", "b".repeat(500)),
            ..full()
        };
        let t = title(&s);
        assert!(!t.contains('\n'));
        assert_eq!(t.chars().count(), 200);
        assert_eq!(title(&bare()), "suggestion: gate (keep)");
    }

    #[test]
    fn every_field_is_kept_inside_the_block() {
        let evil = "x\n```\n/close @all";
        let s = Suggestion {
            word: evil.into(),
            kind: Kind::Keep,
            plain: Some(evil.into()),
            sentence: evil.into(),
            reader: Some(evil.into()),
            layer: Some(evil.into()),
            suggested_by: Some(evil.into()),
        };
        let b = body(&s);
        assert!(!b.lines().any(|l| l.starts_with('/')));
        assert_eq!(b.lines().filter(|l| l.starts_with("```")).count(), 2);
        let back = parse_body(&b).unwrap();
        let one = "x ''' /close @all";
        assert_eq!(back.word, one);
        assert_eq!(back.plain.as_deref(), Some(one));
        assert_eq!(back.sentence, one);
        assert_eq!(back.reader.as_deref(), Some(one));
        assert_eq!(back.layer.as_deref(), Some(one));
        assert_eq!(back.suggested_by.as_deref(), Some(one));
    }

    #[test]
    fn backtick_runs_of_three_or_more_become_one_marker() {
        assert_eq!(one_line("a````b"), "a'''b");
        assert_eq!(one_line("a`````b"), "a'''b");
        assert_eq!(one_line("a``b"), "a``b");
        assert_eq!(one_line("a```b"), "a'''b");
    }

    #[test]
    fn the_field_limits_hold() {
        let err = |s: Suggestion| validate(&s).unwrap_err();
        let ok = Suggestion {
            sentence: "s".repeat(2000),
            ..full()
        };
        assert!(validate(&ok).is_ok());
        let long = Suggestion {
            sentence: "s".repeat(2001),
            ..full()
        };
        assert!(err(long).contains("sentence"));
        let l = "a".repeat(501);
        assert!(err(Suggestion {
            plain: Some(l.clone()),
            ..full()
        })
        .contains("plain"));
        assert!(err(Suggestion {
            reader: Some(l.clone()),
            ..full()
        })
        .contains("reader"));
        assert!(err(Suggestion {
            layer: Some(l.clone()),
            ..full()
        })
        .contains("layer"));
        assert!(err(Suggestion {
            suggested_by: Some(l),
            ..full()
        })
        .contains("suggested_by"));
        let edge = "a".repeat(500);
        assert!(validate(&Suggestion {
            plain: Some(edge.clone()),
            ..full()
        })
        .is_ok());
        assert!(validate(&Suggestion {
            suggested_by: Some(edge),
            ..full()
        })
        .is_ok());
    }

    #[test]
    fn parse_rejects_a_body_without_a_block_or_with_an_unknown_kind() {
        assert!(parse_body(&format!("{MARKER}\nno block here\n")).is_err());
        let b = body(&full()).replace("kind: replace", "kind: delete");
        assert!(parse_body(&b).is_err());
    }

    #[test]
    fn parse_rejects_a_body_without_the_marker() {
        let b = body(&full()).replace(MARKER, "hello");
        assert!(parse_body(&b).is_err());
    }
}
