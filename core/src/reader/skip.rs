//! Skip markers: text between `silverplate: off` and `silverplate: on` is not checked.

use std::sync::LazyLock;

use regex::Regex;

use crate::finding::Format;

pub(crate) const SKIP_GLOSS: &str = "silverplate: off 뒤에 on이 없어 문서 끝까지 검사하지 않았다";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Marker {
    Off,
    On,
}

static COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*<!--\s*silverplate:\s*(off|on)\s*-->\s*$").unwrap());
static ORG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*#\s+silverplate:\s*(off|on)\s*$").unwrap());

/// The marker `line` is, if it is one. The only place that knows the syntax.
pub(crate) fn marker(line: &str, format: Format) -> Option<Marker> {
    let re = match format {
        Format::Org => &ORG,
        Format::Markdown | Format::Text | Format::Html => &COMMENT,
        Format::Json => return None,
    };
    re.captures(line).map(|c| if &c[1] == "off" { Marker::Off } else { Marker::On })
}

/// How many lines of `text` are skip markers, `off` and `on` alike.
pub fn skip_marker_count(text: &str, format: Format) -> usize {
    text.lines().filter(|line| marker(line, format).is_some()).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_by_format() {
        assert_eq!(marker("  <!--silverplate:off-->  ", Format::Markdown), Some(Marker::Off));
        assert_eq!(marker("<!-- silverplate: on -->", Format::Html), Some(Marker::On));
        assert_eq!(marker("# silverplate: off", Format::Org), Some(Marker::Off));
        assert_eq!(marker("# silverplate: off", Format::Markdown), None);
        assert_eq!(marker("<!-- silverplate: off --> x", Format::Markdown), None);
        assert_eq!(marker("<!-- silverplate: off -->", Format::Org), None);
    }

    #[test]
    fn skip_marker_count_counts_off_and_on_lines() {
        let md = "가\n<!-- silverplate: off -->\n나\n<!-- silverplate: on -->\n다\n";
        assert_eq!(skip_marker_count(md, Format::Markdown), 2);
        assert_eq!(skip_marker_count("가\n# silverplate: off\n나\n", Format::Org), 1);
        assert_eq!(skip_marker_count(md, Format::Org), 0);
        assert_eq!(skip_marker_count(md, Format::Json), 0);
    }
}
