//! A long line of markers that never close checks in time linear in its length.

use std::time::{Duration, Instant};

use silverplate_core::{check, Format, TermList};

/// Each of these took from seconds to minutes when every opener searched the rest of its
/// line. The bound is coarse so a slow debug build on a busy machine still passes.
#[test]
fn long_lines_of_unclosed_markers_check_quickly() {
    let lines = [
        ("[".repeat(20_000), Format::Markdown),
        ("[0,10) ".repeat(3_700), Format::Markdown),
        ("](".repeat(10_000), Format::Markdown),
        ("[a](".repeat(5_000), Format::Markdown),
        (" *가".repeat(20_000), Format::Org),
        ("가*a*,".repeat(15_000), Format::Org),
        ("[[a][b ".repeat(15_000), Format::Org),
    ];
    let mut slow = Vec::new();
    for (line, format) in lines {
        let start = Instant::now();
        check(&line, format, &TermList::new()).unwrap();
        let took = start.elapsed();
        if took >= Duration::from_secs(2) {
            let head: String = line.chars().take(8).collect();
            slow.push(format!(
                "{format:?} {head:?}… ({} bytes): {took:?}",
                line.len()
            ));
        }
    }
    assert!(slow.is_empty(), "{slow:#?}");
}
