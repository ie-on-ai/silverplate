//! Path text as Python's `str(Path(arg))` and `Path.suffix` give it.

/// Normalizes `arg` like `str(pathlib.PurePosixPath(arg))`: no `.` parts, no
/// doubled or trailing slashes, but exactly two leading slashes are kept.
pub fn display_path(arg: &str) -> String {
    let leading = arg.bytes().take_while(|&b| b == b'/').count();
    let root = match leading {
        0 => "",
        2 => "//",
        _ => "/",
    };
    let parts: Vec<&str> = arg
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if root.is_empty() && parts.is_empty() {
        return ".".to_string();
    }
    format!("{root}{}", parts.join("/"))
}

/// `Path(arg).suffix`: the last `.` onwards, unless the dot starts the name
/// or ends it. Case is kept.
pub fn suffix(path: &str) -> String {
    let shown = display_path(path);
    let name = shown.rsplit('/').next().unwrap_or("");
    match name.rfind('.') {
        Some(i) if i > 0 && i < name.len() - 1 => name[i..].to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_path_matches_pathlib() {
        for (arg, want) in [
            ("./doc.md", "doc.md"),
            ("a//b.org", "a/b.org"),
            ("a/./b.org", "a/b.org"),
            ("//x.org", "//x.org"),
            ("///x.org", "/x.org"),
            ("dir/", "dir"),
            ("", "."),
            (".", "."),
            ("../x.org", "../x.org"),
        ] {
            assert_eq!(display_path(arg), want, "{arg:?}");
        }
    }

    #[test]
    fn suffix_matches_pathlib() {
        for (arg, want) in [
            ("file.", ""),
            (".org", ""),
            ("a.tar.ORG", ".ORG"),
            ("dir/", ""),
            ("a/b.md", ".md"),
        ] {
            assert_eq!(suffix(arg), want, "{arg:?}");
        }
    }
}
