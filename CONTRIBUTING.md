# Contributing to silverplate

silverplate is a Rust workspace with two crates: `silverplate-core` (`core/`), which reads
documents and matches word lists, and `silverplate` (`src/`), the command-line checker, editor
server and MCP server built on it.

## Build and test

```sh
cargo build
cargo test --workspace
cargo clippy --workspace --all-targets
```

Every change keeps the tests passing and adds no clippy warning.

## Changes

- **A change in behaviour comes with a test that fails without it.** Name the test after what a
  user sees ("an unknown reader is an error naming the known ones"), not after the function.
- **Word lists are data.** The program binary compiles no list into itself; the words come from the
  packs a user configures or passes via `--lists-dir`. This repository includes the four free lists
  in `lists/` and a small starter config in `examples/`. Examples in tests, docs and word lists use
  made-up or common words, never a real organization's internal terms, names or hosts.
- **Messages say what happened and what to do next**, in plain English, and never print a token.
- **`docs/reference.md` is the reference.** A change to a command, an option, a file format or a
  message updates it in the same change; a change to the first steps updates `README.md`.

## Proposing a row for a free list

To add, change or remove a word in one of the free lists, open an issue or send a pull request on
`lists/packs/<pack>/terms.csv` (for example, `lists/packs/plain-en/terms.csv` or
`lists/packs/ai-habits/terms.csv`).

Include four things:

1. **Term:** the word or phrase (and an optional regular expression if the plain text is not enough).
2. **Plain words (gloss):** what to write instead, or what the term means at first use.
3. **Kind (`action`):** `replace`, `explain` or `keep`.
4. **One example sentence:** a short generic sentence showing the term in use (never internal
   company text or private names).

Write glosses and examples in your own words, and name any public source if an idea came from one.
Accepted rows are reviewed by the maintainer and appear in the next release and extension build.

## AI assistance

Most of this code and its documentation was written with AI coding assistants, directed and reviewed
by the maintainer, who is the author of every commit. You may use an assistant too. You are
responsible for what you submit: read it, test it, and make sure you have the right to contribute
it.

## License

By contributing, you agree that your code contributions are licensed under the MIT License
([LICENSE](LICENSE)) and your word-list and documentation contributions are licensed under CC BY 4.0
([CONTENT-LICENSE.md](CONTENT-LICENSE.md)).
