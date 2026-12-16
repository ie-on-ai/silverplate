//! A port of CPython's `_csv.c` reader for the excel dialect (delimiter `,`,
//! quote `"`, doublequote on, no escape character, not strict), fed a list of
//! lines the way `csv.reader(lines)` is.

#[derive(Clone, Copy, PartialEq)]
enum State {
    StartRecord,
    StartField,
    InField,
    InQuotedField,
    QuoteInQuotedField,
}

/// Read records from lines that carry no terminators. A quoted field that runs
/// over a line break joins the lines with no newline between them.
pub(crate) fn read_rows<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut state = State::StartRecord;
    for line in lines {
        for c in line.chars() {
            match state {
                State::StartRecord | State::StartField => match c {
                    '"' => state = State::InQuotedField,
                    ',' => {
                        fields.push(std::mem::take(&mut field));
                        state = State::StartField;
                    }
                    _ => {
                        field.push(c);
                        state = State::InField;
                    }
                },
                State::InField => {
                    if c == ',' {
                        fields.push(std::mem::take(&mut field));
                        state = State::StartField;
                    } else {
                        field.push(c);
                    }
                }
                State::InQuotedField => {
                    if c == '"' {
                        state = State::QuoteInQuotedField;
                    } else {
                        field.push(c);
                    }
                }
                State::QuoteInQuotedField => match c {
                    '"' => {
                        field.push('"');
                        state = State::InQuotedField;
                    }
                    ',' => {
                        fields.push(std::mem::take(&mut field));
                        state = State::StartField;
                    }
                    _ => {
                        field.push(c);
                        state = State::InField;
                    }
                },
            }
        }
        // End-of-line event.
        match state {
            State::InQuotedField => {} // the record continues on the next line
            State::StartRecord => rows.push(Vec::new()),
            _ => {
                fields.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut fields));
                state = State::StartRecord;
            }
        }
    }
    if state == State::InQuotedField {
        fields.push(field);
        rows.push(fields);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_match_python_csv_reader() {
        assert_eq!(
            read_rows(["\"a\"b,c", "x\"y,z", "\"q\"\"r\",s", " \"t\",u"]),
            [
                vec!["ab", "c"],
                vec!["x\"y", "z"],
                vec!["q\"r", "s"],
                vec![" \"t\"", "u"]
            ]
        );
        assert_eq!(
            read_rows(["\"a", "b\",c", "d,e"]),
            [vec!["ab", "c"], vec!["d", "e"]]
        ); // no newline added
        assert_eq!(read_rows(["", "x,y"]), [vec![], vec!["x", "y"]]);
        assert_eq!(read_rows(["\"open"]), [vec!["open"]]);
        assert_eq!(
            read_rows(["a,", ",b", "\"\"", "\"\",x"]),
            [vec!["a", ""], vec!["", "b"], vec![""], vec!["", "x"]]
        );
    }
}
