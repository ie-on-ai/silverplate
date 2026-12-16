//! Python-compatible text primitives.

use std::ops::Range;

/// Python `\s` inside a character class: `\s` plus `\x1c`-`\x1f`.
pub(crate) const SPACE: &str = r"\s\x1c-\x1f";
/// Python `\w` inside a character class.
pub(crate) const WORD: &str = r"\p{L}\p{N}_";

/// Python `str.isspace()` for one character.
pub(crate) fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// Python `str.strip()`.
pub(crate) fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// Python `str.lstrip()`.
pub(crate) fn lstrip(s: &str) -> &str {
    s.trim_start_matches(is_space)
}

/// Python `str.splitlines()` as byte ranges, terminators excluded.
pub(crate) fn splitlines(s: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let end = match c {
            '\r' => {
                if matches!(it.peek(), Some(&(_, '\n'))) {
                    it.next();
                    i + 2
                } else {
                    i + 1
                }
            }
            '\n' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}'
            | '\u{2029}' => i + c.len_utf8(),
            _ => continue,
        };
        out.push(start..i);
        start = end;
    }
    if start < s.len() {
        out.push(start..s.len());
    }
    out
}

/// Python `str.casefold()` (full case folding).
pub(crate) fn casefold(s: &str) -> String {
    caseless::default_case_fold_str(s)
}

/// A precomposed Hangul syllable, U+AC00..=U+D7A3.
pub(crate) fn is_hangul_syllable(c: char) -> bool {
    ('가'..='힣').contains(&c)
}

/// What Python's `(?i)[A-Za-z0-9]` matches: ASCII alphanumerics plus
/// U+0130, U+0131, U+017F and U+212A.
pub(crate) fn is_ascii_alnum_ci(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '\u{130}' | '\u{131}' | '\u{17f}' | '\u{212a}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitlines_matches_python() {
        let s = "a\x0bb\x0cc\x1cd\x1de\x1ef\x1fg\u{85}h\u{2028}i\u{2029}j\rk\r\nl";
        let lines: Vec<&str> = splitlines(s).into_iter().map(|r| &s[r]).collect();
        assert_eq!(
            lines,
            ["a", "b", "c", "d", "e", "f\x1fg", "h", "i", "j", "k", "l"]
        );
        assert_eq!(splitlines("a\n"), vec![0..1]);
        assert_eq!(splitlines(""), Vec::<std::ops::Range<usize>>::new());
        assert_eq!(splitlines("\n\n"), [0..0, 1..1]);
        assert_eq!(splitlines("ab\r\ncd"), [0..2, 4..6]);
    }
    #[test]
    fn whitespace_is_pythons() {
        assert_eq!(strip("\x1f 플릿 \u{3000}"), "플릿");
        assert_eq!(lstrip("  # x"), "# x");
        assert!(is_space('\x1c') && !is_space('\u{feff}'));
    }
    #[test]
    fn strip_and_lstrip_treat_the_separator_controls_as_whitespace() {
        assert_eq!(lstrip("\x1c\x1d\x1e\x1f x \x1c"), "x \x1c");
        assert_eq!(strip("\x1c\x1d\x1e\x1f x \x1c\x1d\x1e\x1f"), "x");
    }
    #[test]
    fn a_lone_trailing_cr_ends_the_last_line_without_an_empty_one() {
        assert_eq!(splitlines("a\r"), vec![0..1]);
        assert_eq!(splitlines("a\rb\r"), [0..1, 2..3]);
        assert_eq!(splitlines("\r"), vec![0..0]);
    }
    #[test]
    fn offsets_after_a_multibyte_char_before_a_terminator_are_bytes() {
        assert_eq!(splitlines("플\r\n플"), [0..3, 5..8]);
        assert_eq!(splitlines("플\r플"), [0..3, 4..7]);
        assert_eq!(splitlines("플\n플"), [0..3, 4..7]);
        assert_eq!(splitlines("플\u{85}플"), [0..3, 5..8]);
        assert_eq!(splitlines("플\u{2028}플\u{2029}"), [0..3, 6..9]);
    }
    #[test]
    fn casefold_is_full_folding() {
        assert_eq!(casefold("* APPENDIX"), "* appendix");
        assert_eq!(casefold("ß ſ"), "ss s");
    }
    #[test]
    fn boundary_classes_match_python() {
        for c in ['a', 'Z', '0', '\u{130}', '\u{131}', '\u{17f}', '\u{212a}'] {
            assert!(is_ascii_alnum_ci(c), "{c}");
        }
        for c in ['é', '_', '가'] {
            assert!(!is_ascii_alnum_ci(c), "{c}");
        }
        assert!(is_hangul_syllable('가') && is_hangul_syllable('힣') && !is_hangul_syllable('ㄱ'));
    }
}
