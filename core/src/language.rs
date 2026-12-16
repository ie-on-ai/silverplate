//! The language of a document, told from the prose the reader keeps.

use crate::finding::{CheckError, Format};
use crate::reader::reader_for;

/// A document language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Korean,
    English,
}

impl Language {
    pub fn from_code(code: &str) -> Option<Language> {
        match code {
            "ko" => Some(Language::Korean),
            "en" => Some(Language::English),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Language::Korean => "ko",
            Language::English => "en",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Language::Korean => "Korean",
            Language::English => "English",
        }
    }
}

/// Korean when `hangul * 5 >= hangul + ascii letters` over the prose of the units read; a text
/// with no letters counts as Korean.
pub fn detect_language(text: &str, format: Format) -> Result<Language, CheckError> {
    let read = reader_for(format).read(text)?;
    let (mut hangul, mut ascii) = (0usize, 0usize);
    for unit in &read.units {
        for c in unit.prose.as_str().chars() {
            if ('\u{AC00}'..='\u{D7A3}').contains(&c) {
                hangul += 1;
            } else if c.is_ascii_alphabetic() {
                ascii += 1;
            }
        }
    }
    Ok(if hangul * 5 >= hangul + ascii { Language::Korean } else { Language::English })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_codes() {
        assert_eq!(Language::from_code("ko"), Some(Language::Korean));
        assert_eq!(Language::from_code("en"), Some(Language::English));
        assert_eq!(Language::from_code("fr"), None);
        assert_eq!((Language::Korean.code(), Language::English.name()), ("ko", "English"));
    }

    #[test]
    fn korean_when_a_fifth_of_letters_are_hangul() {
        let d = |t: &str| detect_language(t, Format::Markdown).unwrap();
        assert_eq!(d("모델 결과를 확인했다."), Language::Korean);
        assert_eq!(d("We checked the model results."), Language::English);
        assert_eq!(d(""), Language::Korean);
        assert_eq!(d("123 456"), Language::Korean);
        assert_eq!(d("가 abcd"), Language::Korean);
        assert_eq!(d("가 abcde"), Language::English);
    }

    #[test]
    fn code_does_not_count() {
        let readme = "# 설치\n\n이 도구는 파일을 읽는다.\n\n```sh\ncargo install --path . --locked\n\
silverplate check README.md --reader process-engineer --json\n```\n\n`silverplate check`를 실행한다.\n";
        assert_eq!(detect_language(readme, Format::Markdown).unwrap(), Language::Korean);
    }
}
