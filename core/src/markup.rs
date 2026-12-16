//! Markup that renders differently from what the writer meant.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::finding::{CheckError, Finding, Kind, Severity, Where};
use crate::mapped::MappedText;
use crate::py::{is_hangul_syllable, strip, SPACE};
use crate::reader::{Unit, UnitKind};
use crate::rules::Rule;

pub(crate) const TILDE_GLOSS: &str =
    r"범위는 3–6처럼 줄표(–)로 쓰거나 \~로 이스케이프한다 (한 문단에 ~가 둘이면 취소선이 된다)";
pub(crate) const EMPHASIS_GLOSS: &str = r#"강조가 적용되지 않는다: 문장부호를 표시 밖으로 옮기거나("**정답**"을), 표시 뒤를 띄우거나, _ 대신 *를 쓴다"#;
pub(crate) const ORG_GLOSS: &str =
    "Org 강조가 적용되지 않는다: 닫는 표시 뒤에 폭 없는 공백(U+200B)을 넣거나 조사까지 표시 안에 넣는다";

/// The first line of a list item: `-`, `*`, `+`, `1.` or `1)` and a space or the end of the
/// line, after optional indent and block quote marks.
static LIST_ITEM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[ \t]*(?:>[ \t]?)*[ \t]*(?:[-*+]|[0-9]{1,9}[.)])(?:[ \t]|$)").unwrap()
});
/// The block quote marks a line starts with.
static QUOTE_MARKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[ \t]*>)*").unwrap());
/// A setext heading's underline or a thematic break, after optional block quote marks: the
/// paragraph before it ends there.
static UNDERLINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^[ \t]*(?:>[ \t]?)*[ \t]*(?:=+|-+|(?:-[ \t]*){3,}|(?:\*[ \t]*){3,}|(?:_[ \t]*){3,})[ \t]*$",
    )
    .unwrap()
});
/// A line that starts an HTML comment, after optional indent and block quote marks.
static HTML_COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[ \t]*(?:>[ \t]?)*[ \t]*<!--").unwrap());
/// A line that starts an HTML block that a blank line ends: an opening or closing tag of
/// CommonMark's block names (its HTML block types 1 and 6).
static HTML_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^[ \t]*(?:>[ \t]?)*[ \t]*</?(?:address|article|aside|base|basefont|blockquote|body|caption|center|col|colgroup|dd|details|dialog|dir|div|dl|dt|fieldset|figcaption|figure|footer|form|frame|frameset|h[1-6]|head|header|hr|html|iframe|legend|li|link|main|menu|menuitem|nav|noframes|ol|optgroup|option|p|param|pre|script|search|section|style|summary|table|tbody|td|textarea|tfoot|th|thead|title|tr|track|ul)(?:[ \t>]|/>|$)",
    )
    .unwrap()
});
/// CommonMark's punctuation: the Unicode P and S categories.
static PUNCTUATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{P}\p{S}]$").unwrap());
/// A URL GFM links by itself, up to the next whitespace.
static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?i:https?://|www\.)\S*").unwrap());
/// A CommonMark autolink: `<scheme:…>` or `<name@host>`.
static AUTOLINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^<(?:[A-Za-z][A-Za-z0-9+.\-]{1,31}:[^\s<>]*|[^\s<>@]+@[^\s<>@]+)>").unwrap()
});

/// A markup finding at `location`, the line its span opens on. `span` is in the document's bytes
/// already: callers map it with `raw.source_span`, and keep it only when `unit.located`.
fn markup_finding(
    rule: &'static str,
    term: &str,
    gloss: &str,
    location: Where,
    span: Option<Range<usize>>,
    repeat: bool,
) -> Finding {
    Finding {
        rule,
        kind: Kind::Markup,
        term: term.to_string(),
        gloss: gloss.to_string(),
        source: String::new(),
        severity: Severity::Warning,
        location,
        span,
        repeat,
    }
}

fn is_punctuation(c: char) -> bool {
    PUNCTUATION.is_match(c.encode_utf8(&mut [0; 4]))
}

/// Whether a delimiter run between `before` and `after` is left-flanking (CommonMark 6.2).
/// `None` is the start or end of the text and counts as whitespace. Swap the two for
/// right-flanking.
fn left_flanking(before: Option<char>, after: Option<char>) -> bool {
    let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
    let punct = |c: Option<char>| c.is_some_and(is_punctuation);
    !space(after) && (!punct(after) || space(before) || punct(before))
}

/// The characters before and after `text[run]`; `None` at the start or end of the text.
fn neighbours(text: &str, run: Range<usize>) -> (Option<char>, Option<char>) {
    (
        text[..run.start].chars().next_back(),
        text[run.end..].chars().next(),
    )
}

/// What pairing needs from a text, in order.
enum Mark {
    /// A whole run of one delimiter character: not escaped, not in a code span or an address.
    Run {
        /// Byte offset in the scanned text.
        at: usize,
        /// Length in bytes; the delimiters are ASCII.
        len: usize,
    },
    /// The text of an inline link or image starts: its runs pair only with each other.
    LinkText,
    /// The innermost link text ends.
    LinkTextEnd,
}

/// The length in bytes of the run of the ASCII character `c` that starts `text`.
fn run(text: &str, c: char) -> usize {
    text.len() - text.trim_start_matches(c).len()
}

/// The length of a backslash escape or a backtick run at the start of `rest`. A backtick run
/// spans its whole code span, which ends at the next run of as many backticks; without one, the
/// run alone is literal.
fn escape_or_code(rest: &str) -> Option<usize> {
    let mut chars = rest.chars();
    match chars.next()? {
        '\\' => chars.next().filter(char::is_ascii_punctuation).map(|_| 2),
        '`' => {
            let n = run(rest, '`');
            let mut at = n;
            while let Some(p) = rest[at..].find('`') {
                at += p;
                let m = run(&rest[at..], '`');
                if m == n {
                    return Some(at + m);
                }
                at += m;
            }
            Some(n)
        }
        _ => None,
    }
}

/// The length of an HTML comment at the start of `rest`: through its `-->`, or to the end of the
/// text when it does not close there, since it may close on a later line. A tilde in a comment
/// is not markup.
fn comment(rest: &str) -> Option<usize> {
    rest.starts_with("<!--")
        .then(|| rest.find("-->").map_or(rest.len(), |i| i + "-->".len()))
}

/// Whether `line` ends inside an HTML comment it opens outside code spans and escapes.
fn ends_in_comment(line: &str) -> bool {
    let mut at = 0;
    while let Some(c) = line[at..].chars().next() {
        let rest = &line[at..];
        if let Some(n) = escape_or_code(rest) {
            at += n;
        } else if rest.starts_with("<!--") {
            match rest.find("-->") {
                Some(i) => at += i + "-->".len(),
                None => return true,
            }
        } else {
            at += c.len_utf8();
        }
    }
    false
}

/// What the scan for a link text's `]` passes over whole: escapes, code spans, autolinks and
/// HTML comments bind tighter than brackets.
fn link_text_skip(rest: &str) -> Option<usize> {
    escape_or_code(rest)
        .or_else(|| AUTOLINK.find(rest).map(|m| m.end()))
        .or_else(|| comment(rest))
}

/// What the scan for a link destination's `)` passes over: a backslash and the character after it.
fn backslash_skip(rest: &str) -> Option<usize> {
    let mut chars = rest.chars();
    (chars.next()? == '\\').then(|| 1 + chars.next().map_or(0, char::len_utf8))
}

/// Where the `close` that matches the `open` at `start` in `text` is: the first `close` outside
/// what `skip` passes over at which the nesting returns to zero; `None` when the text ends first.
/// Each nested `open` is matched once, kept in `known`, and then passed over whole, so a line of
/// thousands of openers that never close is read once, not once for each opener.
fn matching(
    text: &str,
    start: usize,
    (open, close): (char, char),
    skip: fn(&str) -> Option<usize>,
    known: &mut HashMap<usize, Option<usize>>,
) -> Option<usize> {
    if let Some(&found) = known.get(&start) {
        return found;
    }
    // The openers whose scan waits on a nested opener not matched yet, with where it is.
    let mut waiting: Vec<(usize, usize)> = Vec::new();
    let (mut from, mut at) = (start, start + open.len_utf8());
    loop {
        // `Err(nested)` when the scan meets an opener whose match is not known yet.
        let scanned = loop {
            let rest = &text[at..];
            let Some(c) = rest.chars().next() else {
                break Ok(None);
            };
            if let Some(n) = skip(rest) {
                at += n;
            } else if c == open {
                match known.get(&at) {
                    Some(Some(end)) => at = end + close.len_utf8(),
                    Some(None) => break Ok(None),
                    None => break Err(at),
                }
            } else if c == close {
                break Ok(Some(at));
            } else {
                at += c.len_utf8();
            }
        };
        match scanned {
            Err(nested) => {
                waiting.push((from, nested));
                (from, at) = (nested, nested + open.len_utf8());
            }
            Ok(found) => {
                known.insert(from, found);
                match waiting.pop() {
                    None => return found,
                    // The waiting scan goes on from the opener just matched.
                    Some((outer, nested)) => (from, at) = (outer, nested),
                }
            }
        }
    }
}

/// The link texts and destinations of one text, each bracket and parenthesis matched once.
struct Links<'t> {
    text: &'t str,
    /// The `]` that closes each `[` looked up so far; `None` when none does.
    brackets: HashMap<usize, Option<usize>>,
    /// The `)` that closes each `(` looked up so far.
    parens: HashMap<usize, Option<usize>>,
}

impl<'t> Links<'t> {
    fn new(text: &'t str) -> Links<'t> {
        Links {
            text,
            brackets: HashMap::new(),
            parens: HashMap::new(),
        }
    }

    /// The length of a link destination `](…)` at `at`, parentheses balanced.
    fn destination(&mut self, at: usize) -> Option<usize> {
        if !self.text[at..].starts_with("](") {
            return None;
        }
        let close = matching(self.text, at + 1, ('(', ')'), backslash_skip, &mut self.parens)?;
        Some(close + 1 - at)
    }

    /// Where the `]` that closes the `[` at `at` is, when a destination `(…)` follows it: the
    /// text of an inline link or image.
    fn link_text_end(&mut self, at: usize) -> Option<usize> {
        let end = matching(self.text, at, ('[', ']'), link_text_skip, &mut self.brackets)?;
        self.destination(end).map(|_| end)
    }

    /// The length of a URL, an autolink, an HTML comment or a link destination `](…)` at `at`: a
    /// tilde in any of them is part of it.
    fn address(&mut self, at: usize) -> Option<usize> {
        let rest = &self.text[at..];
        match URL.find(rest).or_else(|| AUTOLINK.find(rest)) {
            Some(m) => Some(m.end()),
            None => comment(rest).or_else(|| self.destination(at)),
        }
    }
}

/// The runs of the `delimiters` in `text` and the link texts around them.
fn marks(text: &str, delimiters: &[char]) -> Vec<Mark> {
    let mut links = Links::new(text);
    let mut out = Vec::new();
    // Where the link texts we are in end, innermost last.
    let mut ends: Vec<usize> = Vec::new();
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        while ends.last() == Some(&at) {
            ends.pop();
            out.push(Mark::LinkTextEnd);
        }
        // Nothing skipped runs past the end of the link text it starts in.
        let limit = ends.last().copied().unwrap_or(text.len());
        let rest = &text[at..];
        if let Some(n) = escape_or_code(rest).or_else(|| links.address(at)) {
            at = (at + n).min(limit);
        } else if delimiters.contains(&c) {
            let len = run(rest, c);
            out.push(Mark::Run { at, len });
            at += len;
        } else {
            if c == '[' {
                if let Some(end) = links.link_text_end(at).filter(|&end| end < limit) {
                    ends.push(end);
                    out.push(Mark::LinkText);
                }
            }
            at += c.len_utf8();
        }
    }
    out
}

/// Whether `raw` holds nothing but whitespace and block quote marks: a blank line, in a block
/// quote or not.
fn is_blank(raw: &str) -> bool {
    raw.split('>').all(|part| strip(part).is_empty())
}

/// How many block quotes `raw` is in.
fn quote_depth(raw: &str) -> usize {
    QUOTE_MARKS
        .find(raw)
        .map_or(0, |m| m.as_str().matches('>').count())
}

/// Raw HTML that goes on past the line it starts on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Html {
    /// A comment, up to the line that holds its `-->`, that line included.
    Comment,
    /// An HTML block, up to a blank line.
    Block,
}

/// Which lines are raw HTML, whose Markdown does not render: an HTML block from its first line
/// to a blank line, and an HTML comment from the line it opens on to the one it closes on.
#[derive(Default)]
struct HtmlLines {
    open: Option<Html>,
}

impl HtmlLines {
    /// Whether the line `raw`, given in order, is raw HTML. A line that opens a comment in its
    /// text keeps the lines after it raw until the comment closes; its own text outside the
    /// comment is Markdown.
    fn raw(&mut self, raw: &str) -> bool {
        match self.open {
            Some(Html::Comment) => {
                if raw.contains("-->") {
                    self.open = None;
                }
                true
            }
            Some(Html::Block) if is_blank(raw) => {
                self.open = None;
                false
            }
            Some(Html::Block) => true,
            None if HTML_COMMENT.is_match(raw) => {
                if !raw.contains("-->") {
                    self.open = Some(Html::Comment);
                }
                true
            }
            None if HTML_BLOCK.is_match(raw) => {
                self.open = Some(Html::Block);
                true
            }
            None => {
                if ends_in_comment(raw) {
                    self.open = Some(Html::Comment);
                }
                false
            }
        }
    }
}

/// The cells of a line: the ranges between unescaped `|` outside code spans. A line without one
/// is a single cell.
fn cells(line: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let (mut start, mut at) = (0, 0);
    while let Some(c) = line[at..].chars().next() {
        if let Some(n) = escape_or_code(&line[at..]) {
            at += n;
            continue;
        }
        if c == '|' {
            out.push(start..at);
            start = at + 1;
        }
        at += c.len_utf8();
    }
    out.push(start..line.len());
    out
}

/// An opening tilde: its line and its position in the document.
struct Opener {
    line: usize,
    start: usize,
}

/// Two single tildes in one paragraph render as strikethrough in Markdown, which a writer of a
/// range such as 3~6 does not mean.
#[derive(Default)]
pub(crate) struct MarkdownTildeRule {
    /// The open tildes of the current inline context (a paragraph, heading or table cell).
    open: Vec<Opener>,
    /// The line that would continue the current paragraph.
    next_line: Option<usize>,
    /// How many block quotes the line before is in: a deeper quote starts a new paragraph.
    quote_depth: usize,
    /// Lines of the current paragraph that already have a finding.
    reported: HashSet<usize>,
    html: HtmlLines,
}

impl MarkdownTildeRule {
    /// Pair the single tildes in `unit.raw[within]`.
    fn scan(&mut self, unit: &Unit, line: usize, within: Range<usize>, out: &mut Vec<Finding>) {
        // The openers outside the link texts we are in, set aside until each text ends.
        let mut outside: Vec<Vec<Opener>> = Vec::new();
        let text = &unit.raw.as_str()[within.clone()];
        for mark in marks(text, &['~']) {
            let (at, opens, closes) = match mark {
                // A `~` on its own, not part of `~~`.
                Mark::Run { at, len: 1 } => {
                    let (before, after) = neighbours(text, at..at + 1);
                    let opens = left_flanking(before, after);
                    (within.start + at, opens, left_flanking(after, before))
                }
                Mark::Run { .. } => continue,
                Mark::LinkText => {
                    outside.push(std::mem::take(&mut self.open));
                    continue;
                }
                Mark::LinkTextEnd => {
                    self.open = outside.pop().unwrap_or_default();
                    continue;
                }
            };
            let tilde = unit.raw.source_span(at..at + 1);
            if closes {
                if let Some(open) = self.open.pop() {
                    let repeat = !self.reported.insert(open.line);
                    let span = unit.located.then_some(open.start..tilde.end);
                    // The opener's line, which may be an earlier unit of the paragraph.
                    let location = Where::Line(open.line);
                    out.push(markup_finding(
                        "markdown-tilde",
                        "~",
                        TILDE_GLOSS,
                        location,
                        span,
                        repeat,
                    ));
                    continue;
                }
            }
            if opens {
                self.open.push(Opener {
                    line,
                    start: tilde.start,
                });
            }
        }
    }
}

impl Rule for MarkdownTildeRule {
    fn check(&mut self, unit: &Unit, out: &mut Vec<Finding>) -> Result<(), CheckError> {
        let Where::Line(line) = unit.location else {
            return Ok(());
        };
        let raw = unit.raw.as_str();
        // Raw HTML and a setext underline or thematic break hold no inline context, and end
        // the paragraph as a blank line does.
        let html = self.html.raw(raw);
        let blank = is_blank(raw) || html || UNDERLINE.is_match(raw);
        let depth = quote_depth(raw);
        // A block quote interrupts a paragraph; a lazy continuation line is in fewer quotes.
        let deeper = depth > self.quote_depth;
        self.quote_depth = depth;
        let cells = cells(raw);
        // A line with a `|` is read as a table row, leading pipe or not: each cell is its own
        // context. Splitting prose there can only miss a pair, never make one.
        let row = cells.len() > 1;
        // A heading or a row is a context of its own line.
        let own_line = row || unit.kind == UnitKind::Label;
        if self.next_line != Some(line) || blank || own_line || deeper || LIST_ITEM.is_match(raw)
        {
            self.open.clear();
            self.reported.clear();
        }
        self.next_line = (!blank && !own_line).then_some(line + 1);
        if html {
            return Ok(());
        }
        for cell in cells {
            if row {
                self.open.clear();
            }
            self.scan(unit, line, cell, out);
        }
        Ok(())
    }
}

/// Whether a run of `c` between `before` and `after` can open and can close emphasis (CommonMark
/// 6.2). A `_` that is both left- and right-flanking also needs punctuation on the far side.
fn opens_and_closes(c: char, before: Option<char>, after: Option<char>) -> (bool, bool) {
    let (left, right) = (left_flanking(before, after), left_flanking(after, before));
    if c != '_' {
        return (left, right);
    }
    let punct = |c: Option<char>| c.is_some_and(is_punctuation);
    (
        left && (!right || punct(before)),
        right && (!left || punct(after)),
    )
}

/// The candidate pairs in `text`: a `*`, `**`, `_` or `__` run and the next run of the same
/// characters in its inline context, when the text between them neither starts nor ends with
/// whitespace.
fn emphasis_pairs(text: &str) -> Vec<(Range<usize>, Range<usize>)> {
    let mut out = Vec::new();
    // The runs waiting for a partner, at most one of each kind.
    let mut open: Vec<Range<usize>> = Vec::new();
    // The waiting runs outside the link texts we are in, set aside until each text ends.
    let mut outside: Vec<Vec<Range<usize>>> = Vec::new();
    for mark in marks(text, &['*', '_']) {
        let run = match mark {
            Mark::Run { at, len } if len <= 2 => at..at + len,
            Mark::Run { .. } => continue,
            Mark::LinkText => {
                outside.push(std::mem::take(&mut open));
                continue;
            }
            Mark::LinkTextEnd => {
                open = outside.pop().unwrap_or_default();
                continue;
            }
        };
        let Some(i) = open
            .iter()
            .position(|o| text[o.clone()] == text[run.clone()])
        else {
            open.push(run);
            continue;
        };
        let between = &text[open[i].end..run.start];
        let spaced =
            between.starts_with(char::is_whitespace) || between.ends_with(char::is_whitespace);
        if between.is_empty() || spaced {
            // This run may still pair with the next one.
            open[i] = run;
        } else {
            out.push((open.swap_remove(i), run));
        }
    }
    out
}

/// Whether CommonMark leaves the pair `open`, `close` in `text` as plain text because of Hangul:
/// the opener cannot open after a Hangul syllable, or the closer cannot close before one.
fn unrendered_next_to_hangul(text: &str, open: Range<usize>, close: Range<usize>) -> bool {
    let c = char::from(text.as_bytes()[open.start]);
    let (before, after) = neighbours(text, open.clone());
    // A single mark right after a word joins a name (`회의록_2026_12_01`) or marks a footnote or a
    // product (`매출액*, 영업이익*은`); it is not meant as emphasis.
    if open.len() == 1 && before.is_some_and(|c| !c.is_whitespace()) {
        return false;
    }
    let hangul = |c: Option<char>| c.is_some_and(is_hangul_syllable);
    let opens = opens_and_closes(c, before, after).0;
    let (before_close, after_close) = neighbours(text, close.clone());
    let closes = opens_and_closes(c, before_close, after_close).1;
    let mut opener_fails = !opens && hangul(before);
    let mut closer_fails = !closes && hangul(after_close);
    if c == '_' {
        // `__init__을`, `값은 __x_y__로`: a name, not emphasis.
        let inside = &text[open.end..close.start];
        if inside.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return false;
        }
        // `_임시_파일.txt`: the word goes on past the marks with more than Hangul and
        // punctuation, so it is a name too.
        opener_fails = opener_fails && plain_word(text[..open.start].chars().rev());
        closer_fails = closer_fails && plain_word(text[close.end..].chars());
    }
    opener_fails || closer_fails
}

/// Markdown emphasis that does not render because of the Hangul beside it: `**"정답"**을`,
/// `값이__정답__이다`. Each line is checked alone, each table cell and link text as its own
/// context; raw HTML is not checked.
#[derive(Default)]
pub(crate) struct MarkdownEmphasisRule {
    html: HtmlLines,
}

impl Rule for MarkdownEmphasisRule {
    fn check(&mut self, unit: &Unit, out: &mut Vec<Finding>) -> Result<(), CheckError> {
        let raw = unit.raw.as_str();
        if self.html.raw(raw) {
            return Ok(());
        }
        let mut repeat = false;
        for cell in cells(raw) {
            let text = &raw[cell.clone()];
            for (open, close) in emphasis_pairs(text) {
                if !unrendered_next_to_hangul(text, open.clone(), close.clone()) {
                    continue;
                }
                let span = unit
                    .raw
                    .source_span(cell.start + open.start..cell.start + close.end);
                let term = &text[open];
                out.push(markup_finding(
                    "markdown-emphasis",
                    term,
                    EMPHASIS_GLOSS,
                    unit.location.clone(),
                    unit.located.then_some(span),
                    repeat,
                ));
                repeat = true;
            }
        }
        Ok(())
    }
}

/// Org's markers: bold, italic, underline, verbatim, code and strike-through.
const ORG_MARKERS: [char; 6] = ['*', '/', '_', '=', '~', '+'];

/// A heading's stars and the whitespace after them, which are not text.
static ORG_HEADING_STARS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^\*+[{SPACE}]+")).unwrap());

/// Whether `c` may stand before an opening marker (`org-emphasis-regexp-components`). `None` is
/// the start of the line.
fn org_pre(c: Option<char>) -> bool {
    c.is_none_or(|c| c.is_whitespace() || "-('\"{".contains(c))
}

/// Whether `c` may stand after a closing marker. `None` is the end of the line.
fn org_post(c: Option<char>) -> bool {
    c.is_none_or(|c| c.is_whitespace() || "-.,:!?;'\")}\\[".contains(c))
}

/// An Org marker that may open or close a span.
struct OrgMarker {
    /// Byte offset in the scanned text.
    at: usize,
    c: char,
    /// What it pairs with: `None` is the paragraph's text, `Some(n)` the n-th table cell or link
    /// description.
    context: Option<usize>,
}

/// An Org bracket link at the start of `rest`, `[[target]]` or `[[target][description]]`: its
/// length, and where its description is. `rest` starts at `base` in a line whose `]]`s start at
/// `ends`, in order: found once for the line, so a line of descriptions that never close stays
/// linear.
fn org_link(rest: &str, base: usize, ends: &[usize]) -> Option<(usize, Option<Range<usize>>)> {
    let mut chars = rest.strip_prefix("[[")?.char_indices();
    // The target ends at the first `]` that is not escaped.
    let close = loop {
        match chars.next()? {
            (_, '\\') => {
                chars.next();
            }
            (_, '[') => return None,
            (i, ']') => break "[[".len() + i,
            _ => {}
        }
    };
    match rest[close + 1..].chars().next()? {
        ']' => Some((close + 2, None)),
        '[' => {
            let start = close + 2;
            let first = ends.partition_point(|&e| e < base + start);
            let end = ends
                .get(first)
                .map(|&e| e - base)
                .filter(|&e| e + "]]".len() <= rest.len())?;
            Some((end + 2, Some(start..end)))
        }
        _ => None,
    }
}

/// The markers of `line` from `from` on, outside link targets and URLs, at their offsets in a
/// text where the line starts at `offset`. A table row's cells and each link description are
/// contexts of their own, numbered on from `contexts`.
fn org_markers(line: &str, offset: usize, from: usize, contexts: &mut usize) -> Vec<OrgMarker> {
    let row = line.trim_start().starts_with('|');
    let mut cells = Vec::new();
    let mut start = from;
    if row {
        for (bar, _) in line.match_indices('|') {
            cells.push(start..bar);
            start = bar + 1;
        }
    }
    cells.push(start..line.len());
    let ends: Vec<usize> = line
        .as_bytes()
        .windows(2)
        .enumerate()
        .filter(|(_, w)| w == b"]]")
        .map(|(i, _)| i)
        .collect();
    let mut out = Vec::new();
    for cell in cells {
        let outer = row.then(|| {
            *contexts += 1;
            *contexts
        });
        let mut context = outer;
        // Where the link description we are in ends, at its `]]`.
        let mut description_end = None;
        let mut at = cell.start;
        while at < cell.end {
            if description_end == Some(at) {
                at += "]]".len();
                context = outer;
                description_end = None;
                continue;
            }
            let rest = &line[at..description_end.unwrap_or(cell.end)];
            if let Some(m) = URL.find(rest) {
                at += m.end();
                continue;
            }
            if description_end.is_none() {
                if let Some((len, description)) = org_link(rest, at, &ends) {
                    match description {
                        Some(d) => {
                            *contexts += 1;
                            context = Some(*contexts);
                            description_end = Some(at + d.end);
                            at += d.start;
                        }
                        None => at += len,
                    }
                    continue;
                }
            }
            let Some(c) = rest.chars().next() else { break };
            if ORG_MARKERS.contains(&c) {
                out.push(OrgMarker {
                    at: offset + at,
                    c,
                    context,
                });
            }
            at += c.len_utf8();
        }
    }
    out
}

/// Whether the marker at `at` can open a span, a Hangul syllable before it allowed.
fn org_opens(text: &str, at: usize) -> bool {
    let (before, after) = neighbours(text, at..at + 1);
    (org_pre(before) || before.is_some_and(is_hangul_syllable))
        && after.is_some_and(|c| !c.is_whitespace())
}

/// Whether the marker at `at` can close a span, a Hangul syllable after it allowed.
fn org_closes(text: &str, at: usize) -> bool {
    let (before, after) = neighbours(text, at..at + 1);
    before.is_some_and(|c| !c.is_whitespace())
        && (org_post(after) || after.is_some_and(is_hangul_syllable))
}

/// The candidate spans among the `markers` of `text`, in order, as the offsets of their opener
/// and closer. A span runs from an opener to the next marker of the same character in its
/// context that can close it. Spans inside a span close within it; inside verbatim or code,
/// text is literal.
fn org_spans(text: &str, markers: &[OrgMarker]) -> Vec<(usize, usize)> {
    // The markers that can close a span, by character and context, in order: an opener finds
    // its closer by a binary search, so a line of openers that never close stays linear.
    let mut closers: HashMap<(char, Option<usize>), Vec<usize>> = HashMap::new();
    for (j, m) in markers.iter().enumerate() {
        if org_closes(text, m.at) {
            closers.entry((m.c, m.context)).or_default().push(j);
        }
    }
    let mut out = Vec::new();
    // The closers of the spans we are in, innermost last.
    let mut inside: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < markers.len() {
        if inside.last() == Some(&i) {
            inside.pop();
            i += 1;
            continue;
        }
        let open = &markers[i];
        let limit = inside.last().copied().unwrap_or(markers.len());
        let close = org_opens(text, open.at)
            .then(|| {
                let later = closers.get(&(open.c, open.context))?;
                later[later.partition_point(|&j| j <= i)..]
                    .iter()
                    .copied()
                    // The span holds at least one character.
                    .find(|&j| markers[j].at > open.at + 1)
                    .filter(|&j| j < limit)
            })
            .flatten();
        let Some(j) = close else {
            i += 1;
            continue;
        };
        out.push((open.at, markers[j].at));
        if matches!(open.c, '=' | '~') {
            i = j + 1;
        } else {
            inside.push(j);
            i += 1;
        }
    }
    out
}

/// Whether the word that `chars` read, up to whitespace, is Hangul syllables and then nothing but
/// punctuation other than Org's markers. Pass a text's characters forwards for the word after a
/// point, or reversed for the word before it. They are read only as far as needed, so a long
/// line stays linear.
fn plain_word(chars: impl Iterator<Item = char>) -> bool {
    chars
        .take_while(|c| !c.is_whitespace())
        .skip_while(|&c| is_hangul_syllable(c))
        .all(|c| !(c.is_alphanumeric() || ORG_MARKERS.contains(&c)))
}

/// Whether Org leaves the span from the marker at `open` to the one at `close` as plain text
/// because of a Hangul syllable on exactly one side, the other side being valid. Text that reads
/// as a path, a name, a footnote mark or a range is not taken for emphasis.
fn org_unrendered(text: &str, open: usize, close: usize) -> bool {
    let c = char::from(text.as_bytes()[open]);
    let inside = &text[open + 1..close];
    let before = neighbours(text, open..open + 1).0;
    let after = neighbours(text, close..close + 1).1;
    let hangul = |c: Option<char>| c.is_some_and(is_hangul_syllable);
    // `/home/anna/문서`, `__init__을`, `/src/파일이다`.
    if inside.contains(c) || (c == '/' && inside.is_ascii()) {
        return false;
    }
    if hangul(before) && org_post(after) {
        // One word glued to plain Hangul before it, `값은*정답* 이다`; not a footnote mark
        // (`매출액*, 영업이익*.`) or a range (`1월~3월, 4월~.`). A `~` right after a syllable is
        // the casual tone mark (`네~알겠습니다~`), never code.
        c != '~'
            && !inside.contains(char::is_whitespace)
            && plain_word(text[..open].chars().rev())
    } else if org_pre(before) && hangul(after) {
        // Plain Hangul after it, then punctuation at most: `*정답*을.`, not `/문서/보고서/초안`
        // or `_임시_파일.txt`.
        plain_word(text[close + 1..].chars())
    } else {
        false
    }
}

/// A line kept while a span opened on it may still close on the next one.
struct OrgLine {
    line: usize,
    raw: MappedText,
    /// Where its spans may open: past the closer of a span from the line before.
    settled: usize,
    /// Whether it has an `org-emphasis` finding already.
    reported: bool,
}

/// Org emphasis that does not render because of the Hangul beside it: `*정답*을`, `=x=이고`. A
/// span may cross one line break inside a paragraph; it is reported at its opener's line. Table
/// cells and link descriptions are contexts of their own.
#[derive(Default)]
pub(crate) struct OrgEmphasisRule {
    previous: Option<OrgLine>,
}

impl Rule for OrgEmphasisRule {
    fn check(&mut self, unit: &Unit, out: &mut Vec<Finding>) -> Result<(), CheckError> {
        let previous = self.previous.take();
        let Where::Line(line) = unit.location else {
            return Ok(());
        };
        let raw = unit.raw.as_str();
        let stripped = strip(raw);
        // A blank line ends a paragraph; a fixed-width line (`: …`) is literal.
        if stripped.is_empty() || stripped == ":" || stripped.starts_with(": ") {
            return Ok(());
        }
        // A heading or a table row is a line of its own.
        let label = unit.kind == UnitKind::Label;
        // A span continues from the line just before, in the same paragraph or list item.
        let mut previous =
            previous.filter(|p| p.line + 1 == line && !label && !LIST_ITEM.is_match(raw));
        let from = ORG_HEADING_STARS.find(raw).map_or(0, |m| m.end());
        let mut contexts = 0;
        let (text, split, mut markers) = match &previous {
            Some(p) => {
                let prev = p.raw.as_str();
                let mut markers = org_markers(prev, 0, 0, &mut contexts);
                markers.retain(|m| m.at >= p.settled);
                (format!("{prev}\n{raw}"), prev.len() + 1, markers)
            }
            None => (raw.to_string(), 0, Vec::new()),
        };
        markers.extend(org_markers(raw, split, from, &mut contexts));
        let mut settled = 0;
        let mut reported = false;
        for (open, close) in org_spans(&text, &markers) {
            // A span within the line before was checked with it.
            if close < split {
                continue;
            }
            let end = unit.raw.source_span(close - split..close - split + 1).end;
            let (at, start, seen) = match previous.as_mut() {
                Some(p) if open < split => {
                    settled = settled.max(close - split + 1);
                    let start = p.raw.source_span(open..open + 1).start;
                    (p.line, start, &mut p.reported)
                }
                _ => {
                    let start = unit.raw.source_span(open - split..open - split + 1).start;
                    (line, start, &mut reported)
                }
            };
            if !org_unrendered(&text, open, close) {
                continue;
            }
            out.push(markup_finding(
                "org-emphasis",
                &text[open..open + 1],
                ORG_GLOSS,
                Where::Line(at),
                unit.located.then_some(start..end),
                std::mem::replace(seen, true),
            ));
        }
        self.previous = (!label).then(|| OrgLine {
            line,
            raw: unit.raw.clone(),
            settled,
            reported,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{check, Format, Kind, Severity, TermList};

    /// Each markup finding as `"{line} {rule} {span text}"`.
    fn markup(text: &str, format: Format) -> Vec<String> {
        check(text, format, &TermList::new())
            .unwrap()
            .iter()
            .filter(|f| f.kind == Kind::Markup)
            .map(|f| {
                format!(
                    "{} {} {}",
                    f.location,
                    f.rule,
                    &text[f.span.clone().unwrap()]
                )
            })
            .collect()
    }

    #[test]
    fn two_single_tildes_in_a_paragraph_strike_through() {
        assert_eq!(
            markup("범위는 [3~6]이고 상한은 [4~15]이다.\n", Format::Markdown),
            ["1 markdown-tilde ~6]이고 상한은 [4~"]
        );
        assert_eq!(
            markup("범위는 3~6일이고\n상한은 4~15일이다.\n", Format::Markdown),
            ["1 markdown-tilde ~6일이고\n상한은 4~"]
        );
    }

    #[test]
    fn tildes_that_do_not_strike_through_are_left_alone() {
        for text in [
            "범위는 3~6일이다.\n",
            "범위는 3~6일이다.\n\n상한은 4~15일이다.\n",
            "- 3~6일\n- 4~15일\n",
            "범위는 3\\~6일이고 4\\~15일이다.\n",
            "~~취소~~한 줄\n",
            "`3~6`과 `4~15`\n",
            "```\n3~6 4~15\n```\n",
            "| 3~6 | 4~15 |\n",
            "https://a.com/~ann 와 https://b.com/~lee\n",
        ] {
            assert!(markup(text, Format::Markdown).is_empty(), "{text:?}");
        }
    }

    #[test]
    fn a_tilde_finding_is_on_the_openers_line_and_repeats_there() {
        let text = "a ~b~ c ~d~\n~e\nf~\n";
        assert_eq!(
            markup(text, Format::Markdown),
            [
                "1 markdown-tilde ~b~",
                "1 markdown-tilde ~d~",
                "2 markdown-tilde ~e\nf~",
            ]
        );
        let found = check(text, Format::Markdown, &TermList::new()).unwrap();
        let repeats: Vec<_> = found.iter().map(|f| f.repeat).collect();
        assert_eq!(repeats, [false, true, false]);
        let f = &found[0];
        assert_eq!(
            (f.term.as_str(), f.source.as_str(), f.severity),
            ("~", "", Severity::Warning)
        );
        assert_eq!(f.gloss, "범위는 3–6처럼 줄표(–)로 쓰거나 \\~로 이스케이프한다 (한 문단에 ~가 둘이면 취소선이 된다)");
    }

    #[test]
    fn a_tilde_pair_needs_one_inline_context() {
        assert_eq!(
            markup("- 3~6일\n  4~15일\n", Format::Markdown),
            ["1 markdown-tilde ~6일\n  4~"]
        );
        assert_eq!(
            markup("| 3~6~ | 4~15 |\n", Format::Markdown),
            ["1 markdown-tilde ~6~"]
        );
        assert_eq!(
            markup("| 3~6 \\| 4~15 |\n", Format::Markdown),
            ["1 markdown-tilde ~6 \\| 4~"]
        );
        assert_eq!(
            markup("3\\\\~6 4~15\n", Format::Markdown),
            ["1 markdown-tilde ~6 4~"]
        );
        assert_eq!(
            markup("`a|b` 3~6 4~15\n", Format::Markdown),
            ["1 markdown-tilde ~6 4~"]
        );
        for text in [
            "# 3~6일\n4~15일\n",
            "3~6일\n<!-- silverplate: off -->\n<!-- silverplate: on -->\n4~15일\n",
            "a | 3~6 | 4~15\n",
        ] {
            assert!(markup(text, Format::Markdown).is_empty(), "{text:?}");
        }
    }

    #[test]
    fn tildes_do_not_pair_across_list_items_or_quoted_paragraphs() {
        for text in [
            "1) 3~6일\n2) 4~15일\n",
            "1. 3~6일\n2. 4~15일\n",
            "> - 3~6일\n> - 4~15일\n",
            "> 1) 3~6일\n> 2) 4~15일\n",
            "> 3~6일\n>\n> 4~15일\n",
            "> 3~6일\n> >\n> 4~15일\n",
            // A block quote interrupts a paragraph, and so does a deeper one.
            "3~6일\n> 4~15일\n",
            "> 3~6일\n> > 4~15일\n",
        ] {
            assert!(markup(text, Format::Markdown).is_empty(), "{text:?}");
        }
        // A quoted paragraph goes on over its lines, and over a lazy continuation line.
        assert_eq!(
            markup("> 3~6일\n> 4~15일\n", Format::Markdown),
            ["1 markdown-tilde ~6일\n> 4~"]
        );
        assert_eq!(
            markup("> 3~6일\n4~15일\n", Format::Markdown),
            ["1 markdown-tilde ~6일\n4~"]
        );
    }

    #[test]
    fn html_blocks_comments_and_underlines_end_a_tilde_context() {
        for text in [
            "<!-- 메모: 3~6일, 4~15일 -->\n",
            "<!--\n메모: 3~6일, 4~15일\n-->\n",
            "범위는 3~6일 <!-- 상한은 4~15일 -->\n",
            "<div>3~6일</div>\n<div>4~15일</div>\n",
            "<div>3~6일 4~15일</div>\n",
            "<details>\n3~6일 4~15일\n</details>\n",
            "3~6일\n<p>4~15일</p>\n",
            "3~6일\n---\n4~15일\n",
            "3~6일\n===\n4~15일\n",
            "3~6일\n***\n4~15일\n",
            "> 3~6일\n> ---\n> 4~15일\n",
        ] {
            assert!(markup(text, Format::Markdown).is_empty(), "{text:?}");
        }
        // A blank line ends an HTML block; what follows is Markdown again.
        assert_eq!(
            markup("<div>\n\n3~6일과 4~15일\n\n</div>\n", Format::Markdown),
            ["3 markdown-tilde ~6일과 4~"]
        );
        // So does the line that closes a comment.
        assert_eq!(
            markup("<!--\n3~6일\n-->\n3~6일과 4~15일\n", Format::Markdown),
            ["4 markdown-tilde ~6일과 4~"]
        );
        assert!(
            markup("<div>\n이것이 **\"정답\"**을 준다.\n</div>\n", Format::Markdown).is_empty()
        );
    }

    #[test]
    fn tildes_in_urls_and_link_destinations_are_not_markup() {
        for text in [
            "see https://a.com/~ann (3~6일)\n",
            "www.a.com/~ann 와 3~6일\n",
            "[a](http://x/~ann) 3~6\n",
            "[문서](../~ann/a.md)와 3~6일\n",
            "<ssh://host/~ann> 3~6\n",
        ] {
            assert!(markup(text, Format::Markdown).is_empty(), "{text:?}");
        }
        assert_eq!(
            markup("https://a.com/x 3~6 4~15\n", Format::Markdown),
            ["1 markdown-tilde ~6 4~"]
        );
    }

    #[test]
    fn link_text_is_its_own_context() {
        for text in [
            "[3~6월 보고서](https://a.com/x)와 4~5월\n",
            "![3~6월](a.png)와 4~5월\n",
            "3~6월과 [4~5월 보고서](https://a.com/x)\n",
        ] {
            assert!(markup(text, Format::Markdown).is_empty(), "{text:?}");
        }
        assert_eq!(
            markup("[3~6월과 4~5월](https://a.com/x)\n", Format::Markdown),
            ["1 markdown-tilde ~6월과 4~"]
        );
        // Tildes on both sides of a link still pair, also when the link text is a URL.
        for link in [
            "[보고서](https://a.com/x)",
            "[https://a.com](https://a.com)",
        ] {
            let text = format!("3~6월, {link}, 4~5월\n");
            assert_eq!(
                markup(&text, Format::Markdown),
                [format!("1 markdown-tilde ~6월, {link}, 4~")],
                "{text:?}"
            );
        }
    }

    #[test]
    fn tildes_are_checked_only_in_markdown() {
        let text = "범위는 [3~6]이고 상한은 [4~15]이다.\n";
        for f in [Format::Org, Format::Html, Format::Text] {
            assert!(markup(text, f).is_empty(), "{f:?}");
        }
    }

    #[test]
    fn emphasis_that_does_not_close_or_open_next_to_hangul() {
        assert_eq!(
            markup("이것이 **\"정답\"**을 준다.\n", Format::Markdown),
            ["1 markdown-emphasis **\"정답\"**"]
        );
        assert_eq!(
            markup("이것이 *(초안)*을 준다.\n", Format::Markdown),
            ["1 markdown-emphasis *(초안)*"]
        );
        assert_eq!(
            markup("이것이 __정답__을 준다.\n", Format::Markdown),
            ["1 markdown-emphasis __정답__"]
        );
        assert_eq!(
            markup("값이__정답__이다.\n", Format::Markdown),
            ["1 markdown-emphasis __정답__"]
        );
    }

    #[test]
    fn emphasis_that_renders_is_left_alone() {
        for text in [
            "이것이 **정답**을 준다.\n",
            "이것이 \"**정답**\"을 준다.\n",
            "이것이 **\"정답\"** 을 준다.\n",
            "* 목록 항목\n",
            "- 항목 *강조*는 된다.\n",
            "2 * 3 * 4는 24다.\n",
            "`**\"코드\"**을`\n",
            "snake_case_name을 쓴다.\n",
            "**굵게**\n",
        ] {
            assert!(markup(text, Format::Markdown).is_empty(), "{text:?}");
        }
    }

    #[test]
    fn emphasis_is_checked_only_in_markdown() {
        for f in [Format::Org, Format::Html, Format::Text] {
            assert!(
                !markup("이것이 **\"정답\"**을 준다.\n", f)
                    .iter()
                    .any(|l| l.contains("markdown-emphasis")),
                "{f:?}"
            );
        }
    }

    #[test]
    fn an_emphasis_finding_carries_its_run_and_repeats_on_its_line() {
        let text = "이것이 **\"정답\"**을, *(초안)*을 준다.\n값이__정답__이다.\n";
        assert_eq!(
            markup(text, Format::Markdown),
            [
                "1 markdown-emphasis **\"정답\"**",
                "1 markdown-emphasis *(초안)*",
                "2 markdown-emphasis __정답__",
            ]
        );
        let found = check(text, Format::Markdown, &TermList::new()).unwrap();
        let got: Vec<_> = found.iter().map(|f| (f.term.as_str(), f.repeat)).collect();
        assert_eq!(got, [("**", false), ("*", true), ("__", false)]);
        let f = &found[0];
        assert_eq!((f.source.as_str(), f.severity), ("", Severity::Warning));
        assert_eq!(f.gloss, "강조가 적용되지 않는다: 문장부호를 표시 밖으로 옮기거나(\"**정답**\"을), 표시 뒤를 띄우거나, _ 대신 *를 쓴다");
    }

    #[test]
    fn a_single_mark_after_a_word_is_a_name_or_a_footnote() {
        // Each of these would fire by flanking alone.
        for text in [
            "회의록_2026_12_01.hwp\n",
            "보고서_최종_v2.docx를 보낸다.\n",
            "사용자_id와 사용자_name을 쓴다.\n",
            "매출액*, 영업이익*은 연결 기준이다.\n",
            "영업이익(연결)*과 순이익(별도)*은 줄었다.\n",
        ] {
            assert!(markup(text, Format::Markdown).is_empty(), "{text:?}");
        }
        // After whitespace, a single mark is checked.
        assert_eq!(
            markup("이것이 _정답_을 준다.\n", Format::Markdown),
            ["1 markdown-emphasis _정답_"]
        );
    }

    #[test]
    fn underscores_around_a_name_are_not_emphasis() {
        for text in [
            "__init__을 쓴다.\n",
            "값은 __x_y__로 둔다.\n",
            "이름은 _임시_파일.txt이다.\n",
            "이름은 __임시__파일.txt이다.\n",
        ] {
            assert!(markup(text, Format::Markdown).is_empty(), "{text:?}");
        }
        assert_eq!(
            markup("이것이 __정답__을. 값이__정답__이다.\n", Format::Markdown),
            ["1 markdown-emphasis __정답__", "1 markdown-emphasis __정답__"]
        );
    }

    #[test]
    fn emphasis_marks_in_addresses_are_not_markup() {
        for text in [
            "https://a.com/a__b__를 참고한다.\n",
            "[보고서](docs/값__초안__.md)를 본다.\n",
            "<https://a.com/값__초안__> 참고\n",
        ] {
            assert!(markup(text, Format::Markdown).is_empty(), "{text:?}");
        }
        assert_eq!(
            markup("https://a.com/x **\"정답\"**을\n", Format::Markdown),
            ["1 markdown-emphasis **\"정답\"**"]
        );
        // A code span is skipped, and its backticks are punctuation beside the run.
        assert_eq!(
            markup("**`config`**를 바꾼다.\n", Format::Markdown),
            ["1 markdown-emphasis **`config`**"]
        );
    }

    #[test]
    fn an_emphasis_pair_needs_one_inline_context() {
        for text in [
            "[매출액**](https://a.com/x)과 \"비용\"**은 줄었다.\n",
            "| **a | \"b\"**을 |\n",
        ] {
            assert!(markup(text, Format::Markdown).is_empty(), "{text:?}");
        }
        assert_eq!(
            markup(
                "[**\"정답\"**을](https://a.com/x) 본다.\n",
                Format::Markdown
            ),
            ["1 markdown-emphasis **\"정답\"**"]
        );
        assert_eq!(
            markup(
                "**\"정답\" [문서](https://a.com/x)**를 본다.\n",
                Format::Markdown
            ),
            ["1 markdown-emphasis **\"정답\" [문서](https://a.com/x)**"]
        );
        assert_eq!(
            markup("| 값 | **\"정답\"**을 |\n", Format::Markdown),
            ["1 markdown-emphasis **\"정답\"**"]
        );
    }

    #[test]
    fn org_markers_next_to_hangul_do_not_render() {
        assert_eq!(
            markup("이것이 *정답*을 준다.\n", Format::Org),
            ["1 org-emphasis *정답*"]
        );
        assert_eq!(
            markup("이것이 *\"정답\"*을 준다.\n", Format::Org),
            ["1 org-emphasis *\"정답\"*"]
        );
        assert_eq!(
            markup("값은 =x=이고 ~code~를 쓴다.\n", Format::Org),
            ["1 org-emphasis =x=", "1 org-emphasis ~code~"]
        );
        assert_eq!(
            markup("이것이 /기울임/은 된다.\n", Format::Org),
            ["1 org-emphasis /기울임/"]
        );
        assert_eq!(
            markup("이것이 +취소+는\n", Format::Org),
            ["1 org-emphasis +취소+"]
        );
        assert_eq!(
            markup("이것이 _밑줄_은\n", Format::Org),
            ["1 org-emphasis _밑줄_"]
        );
        assert_eq!(
            markup("이것이 *정답\n후보*를 준다.\n", Format::Org),
            ["1 org-emphasis *정답\n후보*"]
        );
    }

    #[test]
    fn org_text_that_is_not_emphasis_is_left_alone() {
        for text in [
            "이것이 *정답* 이다.\n",
            "범위는 3~6일이고 4~15일이다.\n",
            "* 제목\n",
            "- 항목\n",
            "+ 항목\n",
            "경로는 src/lib/파일이다.\n",
            "파일/폴더/구조를 본다.\n",
            "C++를 쓴다.\n",
            "2026/12/01은 화요일이다.\n",
            "(*주*)는 된다.\n",
            "#+title: *정답*을\n",
            "#+begin_src\n*정답*을\n#+end_src\n",
        ] {
            assert!(markup(text, Format::Org).is_empty(), "{text:?}");
        }
    }

    #[test]
    fn org_emphasis_is_checked_only_in_org() {
        for f in [Format::Markdown, Format::Html, Format::Text] {
            assert!(
                !markup("이것이 *정답*을 준다.\n", f)
                    .iter()
                    .any(|l| l.contains("org-emphasis")),
                "{f:?}"
            );
        }
    }

    #[test]
    fn an_org_finding_carries_its_marker_and_sits_on_the_openers_line() {
        let text = "이것이 *정답*을 =x=이고 *다른\n후보*를 준다. ~code~를\n";
        assert_eq!(
            markup(text, Format::Org),
            [
                "1 org-emphasis *정답*",
                "1 org-emphasis =x=",
                "1 org-emphasis *다른\n후보*",
                "2 org-emphasis ~code~",
            ]
        );
        let found = check(text, Format::Org, &TermList::new()).unwrap();
        let got: Vec<_> = found.iter().map(|f| (f.term.as_str(), f.repeat)).collect();
        assert_eq!(got, [("*", false), ("=", true), ("*", true), ("~", false)]);
        let f = &found[0];
        assert_eq!(
            (f.kind, f.source.as_str(), f.severity),
            (Kind::Markup, "", Severity::Warning)
        );
        assert_eq!(f.gloss, "Org 강조가 적용되지 않는다: 닫는 표시 뒤에 폭 없는 공백(U+200B)을 넣거나 조사까지 표시 안에 넣는다");
    }

    #[test]
    fn an_org_span_crosses_at_most_one_line_break_inside_one_paragraph() {
        for text in [
            "이것이 *정답\n다음\n후보*를 준다.\n",
            "이것이 *정답\n\n후보*를 준다.\n",
            "이것이 *정답\n#+name: x\n후보*를 준다.\n",
            "- 이것이 *정답\n- 후보*를 준다.\n",
            "1) 이것이 *정답\n2) 후보*를 준다.\n",
            "1. 이것이 *정답\n2. 후보*를 준다.\n",
            "* 제목 *정답\n후보*를 준다.\n",
            "이것이 /정답\n** 후보/를 준다.\n",
            // The closer of a span from the line before is not an opener again.
            "이것이 *정답\n후보\"*\" 그리고\n끝*을 준다.\n",
        ] {
            assert!(markup(text, Format::Org).is_empty(), "{text:?}");
        }
        assert_eq!(
            markup("- 이것이 *정답\n  후보*를 준다.\n", Format::Org),
            ["1 org-emphasis *정답\n  후보*"]
        );
    }

    #[test]
    fn org_heading_stars_are_not_markers() {
        assert_eq!(
            markup("** 제목 *정답*을\n", Format::Org),
            ["1 org-emphasis *정답*"]
        );
    }

    #[test]
    fn org_markers_glued_to_the_word_before() {
        assert_eq!(
            markup("값은*정답* 이다.\n", Format::Org),
            ["1 org-emphasis *정답*"]
        );
        for text in [
            // A footnote mark or a range, not emphasis.
            "매출액*, 영업이익*.\n",
            "1단계는 1월~3월, 2단계는 4월~.\n",
            "~/문서/보고서/ 참고\n",
        ] {
            assert!(markup(text, Format::Org).is_empty(), "{text:?}");
        }
    }

    #[test]
    fn a_tilde_glued_to_hangul_is_a_casual_tone_mark() {
        for text in ["네~알겠습니다~\n", "좋아요~ 다음에~\n"] {
            assert!(markup(text, Format::Org).is_empty(), "{text:?}");
        }
        assert_eq!(
            markup("~code~를 쓴다.\n", Format::Org),
            ["1 org-emphasis ~code~"]
        );
    }

    #[test]
    fn org_paths_and_names_are_not_emphasis() {
        for text in [
            "경로는 /home/anna/문서/보고서.org이다.\n",
            "경로는 /src/파일이다.\n",
            "경로는 /문서/보고서/초안이다.\n",
            "이름은 _임시_파일.txt이다.\n",
            "__init__을 쓴다.\n",
            // Markdown bold, which `markdown-leak` reports.
            "이것이 **\"정답\"**을 준다.\n",
        ] {
            assert!(markup(text, Format::Org).is_empty(), "{text:?}");
        }
    }

    #[test]
    fn org_links_urls_and_literal_text_are_skipped() {
        for text in [
            "[[파일 *정답*을 본다]] 참고\n",
            "https://a.com/x(*정답*을 참고\n",
            "[[https://a.com][문서 *정답]]과 후보*를 본다.\n",
            "값은 =a *b*를 c= 이고 ~c /d/는 e~ 이다.\n",
            ": *정답*을\n",
            "| *정답 | 후보*를 |\n",
        ] {
            assert!(markup(text, Format::Org).is_empty(), "{text:?}");
        }
        assert_eq!(
            markup(
                "[[https://a.com][이것이 *정답*을 준다]] 참고\n",
                Format::Org
            ),
            ["1 org-emphasis *정답*"]
        );
        assert_eq!(
            markup("https://a.com/x *정답*을\n", Format::Org),
            ["1 org-emphasis *정답*"]
        );
        assert_eq!(
            markup("| 값 | *정답*을 |\n", Format::Org),
            ["1 org-emphasis *정답*"]
        );
    }
}
