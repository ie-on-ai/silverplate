# silverplate reference

The full manual: every command, option and file format. For installation and first steps, see the
[README](../README.md).

## Commands

### `silverplate check [OPTIONS] FILE...`

Checks every file, then prints all findings. `-` reads standard input.

```text
$ silverplate check examples/draft-en.md
examples/draft-en.md:3: unexplained: MTBF → mean time between failures
examples/draft-en.md:8: replace: deep dive → detailed review
```

Each line is `path:where: kind: term`, followed by ` → gloss` when the list
gives one. `where` is a line number, or a JSON pointer for JSON input.

| Option | Meaning |
|---|---|
| `--terms CSV` | Add another word list. Repeatable. |
| `--no-default-terms` | Skip the default packs named in `config.toml`. |
| `--reader ID` | Also load the word layer of one reader (see Readers); an engineer reader also drops the management rows of every list. |
| `--pack ID` | Add the rows of a pack chosen by name (`named_packs` in `config.toml`). Repeatable; commas allowed. |
| `--language ko\|en` | Treat every input as written in this language; without it each input is checked in the folder's `language`, else the language it is written in. |
| `--model NAME` | The model that wrote the text, kept in the record, e.g. `claude-opus-5-5`. Default: the `SILVERPLATE_MODEL` environment variable. The option wins. |
| `--json` | Print the findings as a JSON list. |
| `--format org\|md\|html\|txt\|json` | Treat every input as this format. |
| `--document NAME` | Record the check under this name instead of the file's path. One input only (a file or `-`); with more it is a usage error. |
| `--record` | Record the check even with `--no-default-terms` or `--terms`. |
| `--no-record` | Do not record the check. |
| `--lists-dir DIR` | Read the word lists from this folder instead of the config folder: one with a `config.toml`, such as the Claude Desktop extension's `lists` folder or the repository's `lists/`. Your own rows and packs still come from the config folder. A folder with no `config.toml` is a usage error. |

Long options may be shortened to a unique prefix (`--no-def`, `--js`).

The model name is the AI's own claim, and silverplate does not check it. It is trimmed and
lowercased, spaces become `-`, only Latin letters, digits and `._:/@+-` are kept, and it is cut
to 64 characters, so a report made from the record holds no other text. An empty name means no model, and `SILVERPLATE_MODEL` is then used. There is no list of allowed
names. A model named `editor` or `unknown` counts as `unknown`. Each check is also recorded with its length in characters.

Without `--format`, the file suffix decides: `.org`, `.html` or `.htm`,
`.json`, `.txt` is plain text (read like Markdown, without the Markdown checks),
anything else is Markdown. Standard input is Markdown.

Exit codes: `0` no findings, `1` findings, `2` a usage error (an unreadable
file, invalid UTF-8, a bad list or config, bad JSON). On a usage error
nothing is printed to standard output.

Every check is written to the local record (see "The record" below), except with
`--no-record` or `SILVERPLATE_RECORD=0`, and except with `--no-default-terms` or `--terms`
unless `--record` is given: those check against other lists than your own, so they are
measurements, not writing.

When standard output is a terminal, text output can start and end with a
greeting and a farewell taken from a pack (see below). Piped output and
`--json` never have them.

### `silverplate guide [--reader ID] [--pack ID]... [--language ko|en]`

Prints the writing guidance: the text of the `golden_apple` prompt and the
`writing_guide` tool (see `silverplate mcp`), for a shell or a client that has no
MCP server. `--reader` writes for one reader, as in `check`. `--pack` adds a pack
chosen by name (`named_packs` in `config.toml`); repeat it, or give several ids
separated by commas. `--language` is the language of the document: `ko` or `en`; without
it, the `language` in the current folder's `.silverplate.toml`, then Korean. Packs for the
other language are not loaded, and the guide offers only the named packs for this language. Like `check`, `guide` reads the current folder's `.silverplate.toml`, and it applies in
full: its `terms`, `packs` and `default_packs = false`, the folder's `.jargon-terms.csv`, its
`language`, and its `chosen_packs`, which are added before the `--pack` ones. A broken
`.silverplate.toml` makes `guide` fail (exit code `2`). When registers (sentence-ending packs) are
configured and none is chosen, the guide lists them. The lists are read as `check` reads them: the local config
folder, the copy in copy-only mode, or the packs repo.

Exit codes: `0` the guidance is printed, warnings or not (they are in the text,
under `## Warnings`); `2` the lists do not load, or the reader or a pack is
unknown, with the message on standard error and nothing on standard output.

### `silverplate lsp [--lists-dir DIR]`

A language server over standard input and output (stdio).

With `--lists-dir DIR` the word lists come from that folder, as in `check`; your
own rows and packs still come from the config folder. A folder with no `config.toml` stops the
server before it starts, with exit code `1` and the reason on standard error.

- For each document it walks up from the document's folder to the first
  `.silverplate.toml` or `.jargon-terms.csv`, then loads those plus the default
  packs and your personal rows. Lists reload on every check.
- If a list cannot be loaded it shows an error message and publishes no
  diagnostics, so a failure never looks like a clean document.
- When the program file is replaced by an update, it shows one message,
  "silverplate was updated; restart silverplate in your editor to use the new version.", and
  keeps running the old program until the editor restarts it.
- A check made when a document is opened or saved is written to the record; a check
  made while you type is not. `SILVERPLATE_RECORD=0` switches it off.
- Each diagnostic covers the term, using UTF-16 columns. The message is
  `kind: term → gloss`, followed by a `from: <source>` line when the list
  gives a source. The diagnostic source is `silverplate` and the code is the kind.
- `replace`, `markdown-leak` and `markup` (broken emphasis and single-tilde
  strikethrough) are warnings; `unexplained` and an unclosed `silverplate: off`
  marker (`skip-marker`) are information. Every occurrence of a `replace` term
  is underlined; an `unexplained` term only at its first use.

By default the server checks every document it is given. An editor that
starts it automatically can send `initializationOptions.requireProject: true`
(default `false`). Then a document outside a folder that opted in, or one that
is not a `file:` URI, gets an empty diagnostics list and no lists are loaded
for it. Documents inside an opted-in folder are checked as usual.

The server exits with `0` after `shutdown` and `exit`. An `exit` without a
`shutdown` first exits with `1`, as the protocol asks.

#### Editor and wrapper setup

GUI applications and background daemons (the Emacs daemon, Claude Desktop) often
start without the shell's environment or `PATH`. Give them `silverplate`'s absolute
path (`command -v silverplate` prints it). If you also keep settings in environment
variables, such as the shared-lists settings in "Packs repo and shared lists", a small
wrapper script can load them first and then run `silverplate`; give the clients the
wrapper's path instead:

```sh
#!/bin/sh
# Load the shared-lists settings, if you use them (see "Packs repo and shared lists").
[ -f "${XDG_CONFIG_HOME:-$HOME/.config}/silverplate/packs-env.sh" ] && . "${XDG_CONFIG_HOME:-$HOME/.config}/silverplate/packs-env.sh"
exec "$HOME/.cargo/bin/silverplate" "$@"
```

`packs-env.sh` is your own file: it exports the shared-lists variables, reading the token from
your system's keychain or secret store each time it runs. Never write the token itself in it (see
"The token").

The examples below run `silverplate` by name; use the absolute path or the wrapper
where your editor starts without your shell's `PATH`.

**Emacs (Eglot + Flymake):**

Auto-starts in folders that opt in (`.silverplate.toml` or `.jargon-terms.csv`
in the folder or a parent), passing `:requireProject t` so Eglot skips buffers
outside opted-in folders. Running `M-x eglot` interactively checks any Org or
Markdown buffer even without an opt-in file:

```elisp
(defun my/silverplate-contact (interactive _project)
  "Eglot contact for silverplate; INTERACTIVE starts check every buffer."
  (if interactive
      '("silverplate" "lsp")
    '("silverplate" "lsp" :initializationOptions (:requireProject t))))

(defun my/silverplate-opted-in-p ()
  "Non-nil when the current file sits in a folder that opts in to silverplate."
  (and buffer-file-name
       (not (file-remote-p buffer-file-name))
       (locate-dominating-file
        buffer-file-name
        (lambda (dir)
          (or (file-exists-p (expand-file-name ".silverplate.toml" dir))
              (file-exists-p (expand-file-name ".jargon-terms.csv" dir)))))))

(defun my/silverplate-maybe-ensure ()
  "Start silverplate through eglot when this file opts in and silverplate is installed."
  (when (and (executable-find "silverplate") (my/silverplate-opted-in-p))
    (eglot-ensure)))

(with-eval-after-load 'eglot
  (add-to-list 'eglot-server-programs
               '((org-mode markdown-mode gfm-mode) . my/silverplate-contact)))
(add-hook 'org-mode-hook #'my/silverplate-maybe-ensure)
(add-hook 'markdown-mode-hook #'my/silverplate-maybe-ensure)
```

**Neovim (native LSP):**

```lua
if vim.fn.executable("silverplate") == 1 then
  vim.lsp.config("silverplate", {
    cmd = { "silverplate", "lsp" },
    filetypes = { "org", "markdown", "html", "text" },
    root_markers = { ".silverplate.toml", ".jargon-terms.csv" },
    workspace_required = true,
  })
  vim.lsp.enable("silverplate")
end
```

### `silverplate mcp [--lists-dir DIR]`

An MCP (Model Context Protocol) server over standard input and output, for AI
assistants and coding harnesses (Claude Desktop, Claude Code, Codex, OpenCode,
Antigravity and others). It offers ten tools — four read-only check and guide
tools, `suggest_term`, and five local personalization, pack and record tools — plus
the `golden_apple` prompt.

With `--lists-dir DIR`, the word lists (`config.toml` and its packs) come from DIR and
nothing else: the config folder's own `config.toml`, packs and readers are not read, no
packs repo is contacted, and nothing is written into DIR. Your personal rows and the packs
of your own still come from the config folder (see "Personal rows"). `suggest_term` is not
offered then, since there is nobody to send a word to, so nine tools are listed. A DIR without
a `config.toml` stops the server with a message. The Claude Desktop extension starts the
server this way, with the lists it carries.

**After an update.** A running server notices when its program file has been replaced (for
example by `cargo install`) and, before it answers the next request, moves to the new program on
the same connection: no message is lost and nothing needs restarting. It then tells the AI app
that its tools and prompts may have changed, so new fields can be used at once. It switches only
when the new file has stopped changing and `silverplate --version` runs; otherwise it keeps the
old program and tries again (up to three times, five seconds apart, when the new program is slow
to start). Servers started by a version from before this feature cannot do this: restart their
AI app or session once.

The tools:

- `check_text` checks a draft passed in the call. Optional `format` (`org`,
  `md`, `html`, `txt` or `json`; default `md`) and `project_dir` (an absolute
  folder whose `.silverplate.toml` and `.jargon-terms.csv` are added, as the CLI
  adds them from its working directory; its `chosen_packs` and `language` apply).
- `check_file` checks a file by absolute path, with an optional `format`. Its
  lists come from the first folder above the file holding `.silverplate.toml` or
  `.jargon-terms.csv`, plus the default packs; that folder's `chosen_packs` and
  `language` apply.
- `list_readers` lists the configured readers as
  `{readers: [{id, name, audience}]}`, `audience` being `management` or `engineer`.
- `writing_guide` gives the `golden_apple` prompt's text as a tool, for clients that
  cannot show prompts, with the same optional `reader` and `packs`, plus `language` (`ko` or
  `en`; anything else is a tool error) and `project_dir` (an absolute path to an existing
  folder, as in `check_text`: its `.silverplate.toml` `chosen_packs` and `language` apply). The
  `golden_apple` prompt takes the same four arguments. Result `{guide, warnings}`. A
  failure (unknown reader or pack, a list that does not load) is a tool error.

Both check tools take an optional `document`, a name for the draft (a file name or a
title, never its text), so that checks of one draft count as one document in the record and
`silverplate record` can tell what happened to each finding. Both take an optional `reader` (an id from `list_readers`) that adds
that reader's word layer, as `silverplate check --reader` does; an unknown id is
a tool error. They also take an optional `packs` (comma-separated ids of packs chosen by
name, as `--pack` does, and of packs of your own; an unknown id is a tool error that lists
both kinds) and `language` (`ko` or `en`; anything
else is a tool error). Without `language`, the folder's `language` in `.silverplate.toml`
decides, then the language the text is written in; only packs of that language load. Both return the findings `silverplate check --json` gives for the same input, as
`structuredContent` `{clean, findings, warnings}` (findings with the same five
keys; warnings are list problems such as an unknown setting) and the CLI's text
lines as text content. A list that fails to load, an unreadable file, something
that is not a regular file, input over 2 MB, or a missing, unknown or mistyped
argument is a tool error (`isError: true`) naming the problem, never a clean
result. A `null` optional argument counts as absent. The server's instructions
tell the model how to fix each kind of finding.

Both check tools also take an optional `model`, the name of the model that wrote the text, kept
in the record as `--model` does. The server's instructions tell the AI to pass its own name.
Without it, `SILVERPLATE_MODEL` in the server's environment is used, and the argument wins over
it. Checks made by `silverplate lsp` (the editor) never get a model, whatever the environment.
The hosted checker (`serve`) accepts `model` too, and records nothing.

#### Suggesting words

A fifth tool, `suggest_term`, is listed except when the server runs with `--lists-dir`. With a packs repo (see below)
it sends a word suggestion to the people who keep the lists, as an issue in the packs project.
It takes `word`, `kind` (`replace`, `explain` or `keep`) and `sentence`, and
optionally `plain` (needed for `replace`), `reader`, `layer` and `suggested_by`.
It never changes a list: the word stays inactive until someone accepts the
issue. In copy-only mode, when GitLab is not reachable or when the token is
refused, it answers `Not sent: ...` as a tool error and saves nothing. With no
packs repo configured (local mode), it adds a personal row instead, live at once
(see "Personal rows"), so the model asks the writer first.

#### Personal rows and the record in the AI apps

Six more tools work on this computer only (not in the hosted server):

- `add_personal_row` adds a row (`term`, optional `regex`, `kind` of `keep`, `replace` or `explain`, `plain`
  for `replace`, and exactly one of `reader`, `all` and `pack`). Call it first with
  `write: false` (the default): it counts how many findings the row would change in
  `preview_path` or `preview_text` and writes nothing. Give the preview the `packs` the draft
  is checked with, so it counts what that check finds. Only the call with `write: true` adds
  the row. It also takes `sentence` and `document`, as `personal add` does.
  - `regex` is an optional regular expression for matching inflected forms (such as from
    `scan_voice`). It must be at most 500 bytes, have no line breaks, and compile cleanly before
    previewing or saving.
  - `pack` is the id of a pack of your own (see "Packs of your own"). A new id makes the
    pack with this row and needs `pack_name`, the name you gave it, in any language. An
    existing pack keeps its name. An id that a pack of the word lists has is refused.
- `list_personal_rows` lists the rows, with an optional `reader` or `pack`.
- `remove_personal_row` removes the row of a `term` for exactly one of `reader`, `all` and
  `pack`. Removing the last row of a pack of your own removes the pack.
- `list_packs` lists the packs a check can name in `packs`, as
  `{packs: [{id, name, own, language}, …, {id, name, own, rows}]}`: the packs chosen by name
  in the word lists (`own: false`), then your own (`own: true`, with the number of rows).
- `scan_voice` scans past documents or folders on this computer (read-only) against
  `voice/{ko,en}.csv` clusters to find words the writer uses consistently instead of common
  substitutes. It takes `paths` (required array of absolute paths) and optionally `language`
  (`ko` or `en`), `min_docs` (integer `>= 1`), `draft` or `draft_path` (mutually exclusive),
  `format`, and `pack` (to check kept or already-added status). It returns ranked proposals and
  optional hits on the current draft; call `add_personal_row` only after the writer approves
  each row.
- `record_summary` gives what `silverplate record` prints, with an optional `since`.

#### The golden apple prompt

The server also offers one MCP prompt, `golden_apple`, with an optional `reader`
argument. It hands the model the writing guidance (the packs' guide texts) and the
merged word list, as replace, explain and keep lines, so a report for management
is drafted with the fitting words from the start instead of being fixed
afterwards. It ends with the steps to finish: run `check_text` with `document` set to the
draft's file name or title (and with the reader),
have the draft reread as that reader would, and, when the writer disagrees with a
finding, propose one personal row, preview it with `add_personal_row` and add it only
after a yes. With no reader it lists, above the
words, the readers that have their own words, and asks the user to start the
prompt again with `reader` set when the report is for one of them. Load
warnings (for example an empty `default_packs`) appear in a `## Warnings`
section, which also warns when the guide texts together pass 8,000 characters. The
prompt follows the reader's audience: management by default, or engineer when the
reader's pack says `audience = "engineer"`, which changes the opening line, the
guide texts and the words used (see the `guide`, `management_guide` and
`engineer_guide` pack keys), and marks engineer readers in the offered list. The
lists are reloaded on every request. An
unknown reader or prompt is a protocol error (`-32602`), a list that fails to
load `-32603`.

An optional `packs` argument adds packs chosen by name (`named_packs` in
`config.toml`): comma-separated ids such as `howto` or `howto,mapping`, with spaces
around the commas ignored and a repeated id counted once. Each chosen pack's guidance
comes after the guide texts under its own heading,
``## Guide for this document: <name> (`<id>`)``, with its own 2,000-character budget
that does not count toward the 8,000. A chosen pack with neither text nor rows for the
reader's audience gives a warning. With no pack chosen, the text lists the packs that can be
chosen. An unknown pack id is a protocol error (`-32602`) in the prompt and a tool
error in `writing_guide`.

It speaks the initialization-based protocol versions `2025-11-25` and
`2025-06-18`. A client that tries the newer stateless protocol first gets
"method not found" for its probe and falls back; a client that speaks only the
newer protocol cannot connect. Register it with an absolute path, because
desktop clients start servers with a minimal `PATH`:

```sh
claude mcp add --scope user silverplate -- /absolute/path/to/silverplate mcp
```

```json
{
  "mcpServers": {
    "silverplate": { "command": "/absolute/path/to/silverplate", "args": ["mcp"] }
  }
}
```

The second form goes in a desktop client's configuration file (for Claude
Desktop, `claude_desktop_config.json`).

### `silverplate packs sync|status|verify DIR|export OUT|import DIR`

Manages the local copy of the shared word lists. See "Packs repo and shared
lists" below for the setup.

| Command | Meaning |
|---|---|
| `packs sync` | Ask GitLab now and fetch the newest lists. |
| `packs status` | Show the packs repo and the copy in use. |
| `packs verify DIR` | Check a checkout of the project before a commit. Exit `1` on problems. |
| `packs export OUT` | Copy the lists in use into an empty folder. |
| `packs import DIR` | Use an exported folder as the lists, unless the copy here is newer. |

### `silverplate personal`

Your own corrections, live at the next check. See "Personal rows" below.

```text
$ silverplate personal add FEA --keep --all
added to ~/.config/silverplate/personal/terms.csv: keep FEA (all writing)
$ silverplate personal add 재다 --use 측정하다 --reader engineer --preview report.md
preview: 3 findings of "재다" in report.md would suggest "측정하다" instead
$ silverplate personal list
all writing: keep FEA (personal 2026-12-02)
$ silverplate personal remove FEA --all
removed from ~/.config/silverplate/personal/terms.csv: FEA
```

| Command | Meaning |
|---|---|
| `personal add TERM (--keep \| --use WORDS \| --explain) (--reader ID \| --all \| --pack ID)` | Add the row. Adding a term that already has a row for that scope replaces it, and the message says so. `--pack ID` adds to a personal pack (pass `--pack-name NAME` to create a new one). |
| `personal list [--reader ID \| --pack ID]` | One line per row: `<scope>: <what it does> (<source>)`. With none: `no personal rows yet (<folder>)`. |
| `personal remove TERM (--reader ID \| --all \| --pack ID)` | Remove the row of that term for that scope. Removing the last row of a personal pack removes the pack. |

`add` also takes `--regex PATTERN` (optional regular expression matching inflected forms, at
most 500 bytes, no line breaks, compiled before preview or write), `--pack-name NAME` (only with
`--pack`), `--by NAME` (kept in the row's `source`; default `personal`),
`--sentence TEXT` and `--document NAME_OR_FILE` (see "The record"), and
`--preview FILE`, which counts what the row would change in FILE and writes nothing.
A preview says `preview: "<term>" has no row yet; the new row would add N findings in FILE`,
or `preview: N findings of "<term>" in FILE would be removed` (for `keep`), `would suggest "<words>" instead` or
`would ask to explain it at first use`. An unknown reader or personal pack, an invalid regex,
or an empty term or wording, is an error (exit `2`).

### `silverplate voice scan PATH...`

Scans your past documents or folders (`.md`, `.org`, `.html`, `.htm`, `.txt`) offline against
curated synonym clusters in `voice/ko.csv` and `voice/en.csv` inside the lists folder. It is
strictly read-only: it writes nothing to your config folder or local record.

```text
$ silverplate voice scan ~/posts --lists-dir ./lists --draft current.md
$ silverplate voice scan ~/posts --clusters ./en.csv --language en --json
```

| Option | Meaning |
|---|---|
| `--language ko\|en` | Restrict the scan to Korean or English documents. |
| `--min-docs N` | Override the minimum number of documents where the preferred word must appear (default `max(3, ceil(0.25 * M))`). |
| `--clusters FILE` | Use a cluster CSV file instead of `<lists_dir>/voice/{ko,en}.csv`. |
| `--lists-dir DIR` | Read word lists and `voice/` clusters from DIR. |
| `--draft FILE` | Show which proposals match lines in this current draft. |
| `--pack ID` | Check `kept` and `already_added` status against this personal pack. |
| `--json` | Print the scan result as JSON. |

Each cluster CSV has columns `cluster,term,regex,note` (`#` comments and blank lines skipped).
Every cluster holds at least two members, each `term` appears in at most one cluster per
language, and each `regex` is at most 500 bytes. Scoring is symmetric: whichever member appears
in the most documents wins if it meets `min_docs`, and another member is proposed when it
appears in at most 10% of documents and the preferred word appears in at least four times as
many documents. Existing personal `keep` rows are marked `kept`, existing `replace` rows in the
target scope are marked `already_added`, and rows already covered by an active default pack are
marked `covered`.

Exit codes: `0` success, `2` usage or cluster error (no readable documents, missing cluster
files, invalid regex).

### `silverplate record [--since YYYY-MM-DD] [--json]`

Shows what happened to the findings, read from the local record (see "The record").
`--since` counts only checks made on or after that day (your local midnight).

Per pack and rule, the columns are:

| Column | Meaning |
|---|---|
| `fired` | Findings that appeared. A finding that stays through later checks of the same document counts once. |
| `accepted` | Findings that were gone in the next check of the same document, with the lists unchanged. |
| `overridden` | Findings that went away because you added a row for the term, or because you added a `silverplate: off` marker. |
| `lists changed` | Findings that went away while the lists changed. Shown only when there are some. |
| `left` | Findings still there in each document's last check. |

It also shows the most overridden words, your own rows, and how many rows of the current
lists never fired. Known limits: a finding whose paragraph was deleted counts as accepted; a
file checked for two readers or with different chosen packs counts in both; and checking the
same file from folders with different project settings can show findings as "lists changed".
The lists include the program: restart the editor and AI apps after an install, or their
servers and the new command line take turns showing findings as "lists changed". A row added
while a long `check *.md` run is under way can still count a finding of that run as accepted.
A check of text with no document name fires but is never "left".

### `silverplate report --since YYYY-MM-DD [--until YYYY-MM-DD] [--out DIR]`

Writes a Markdown file and a JSON file for a period, from the local record (see "The record"),
and prints the Markdown path. The files are `silverplate-report-<since>-<until>.md` and
`silverplate-report-<since>-<until>.json`.

| Option | Meaning |
|---|---|
| `--since DATE` | First day of the period, `YYYY-MM-DD`, from your local midnight. Required. |
| `--until DATE` | Last day of the period. Both days are included. Today by default. |
| `--out DIR` | The folder for the files. The current folder by default. |
| `--lists-dir DIR` | Name the public packs of this lists folder instead of your own configuration's: the `lists` folder of the Claude Desktop extension, if your checks ran there. |

A draft is the checks of one document for one reader and one set of chosen packs, as in
`silverplate record`. A check with no document name is a draft of one check. A draft belongs
to the model of its first check, else `editor` (checks made in your editor), else `unknown`.
It counts when its first check falls in the period, and its last check is its last check in
the period.

For each model, in Korean, in English and in both together, the report gives:

- the number of drafts and characters;
- **findings per 1,000 characters** at the first check of each draft;
- **fixed by the last check**: one minus the findings at the last check over the findings at
  the first, for drafts checked at least twice with the same lists. A draft whose lists changed
  between those two checks (an update, or a personal row you added) is left out, since its count
  changed without a change to the text.

A model with fewer than 3 drafts shows its counts but not these two numbers. `unknown` shows
counts only. Drafts with no recorded length are left out of the per-1,000 number and counted
in a "no length" line. For each pack the report gives fired, accepted, overridden and left, as
`silverplate record` does. Model names are the AI's own claim, and the drafts differ between
models, so read each number with its counts. The report does not rank models.

A pack is named only when its `pack.toml` has `public = true` and it is listed in
`default_packs` or `named_packs` in `config.toml` (see "Configuration"): your own, or that of
the folder given with `--lists-dir`. Every
other pack, and every personal row, is folded into one line, "personal (N packs)", with counts
only. For each public pack the report also gives its up to five most fired words. A public pack
that fired but is no longer in `config.toml` is folded into "personal".

"Packs used" lists every public pack in `default_packs`, and each public pack in `named_packs`
that a draft in the period chose, whether or not it fired. Each has a version: the first 12 hex
characters of the SHA-256 of its list files, taken when the report is made. A pack whose list
files cannot be read then is listed as "not found at report time".

**The report never contains** the text of a draft, document names or keys, content hashes,
paths, the words of your personal rows, the fingerprints of the lists, or the ids of packs
that are not marked public. An empty period still writes both files, with zero drafts.
silverplate checks your words against your lists. It is not a way to pass an AI detector.

## The hosted server (`serve`)

`silverplate serve` is the free checker as a public MCP server over HTTP, for AI apps that
connect only to remote MCP servers. It is not in the usual build: build it with the `hosted`
feature, which adds an HTTP server and an async runtime that the command line never loads:

```sh
cargo build --release --locked --no-default-features --features hosted
```

```
silverplate serve --config DIR [--bind ADDR] [--port PORT] [--path-limit N] [--total-limit N] [--max-busy N] [--counts-every SECONDS]
```

| Option | Default | Meaning |
|---|---|---|
| `--config DIR` | (required) | The config folder whose default packs are served, the folder that holds `config.toml`. It must exist. |
| `--bind ADDR` | `127.0.0.1` | The address to listen on; `0.0.0.0` listens on every interface, as in a container. |
| `--port PORT` | `8080` | The port; `0` picks a free one. |
| `--path-limit N` | `600` | Requests per minute on each MCP path. |
| `--total-limit N` | `1200` | Requests per minute on all MCP paths together. |
| `--max-busy N` | `8` | MCP requests being answered at once, 1 to 256. |
| `--counts-every SECONDS` | `600` | How often the reach counts are printed, 1 to 86400 seconds (see "Reach counts" below). |

Before it listens, it loads the lists it will serve, as a check or a guide would: for Korean and
for English, the default packs alone and with each pack chosen by name that serves that
language. If one of those loads fails or gives a warning, it prints
`silverplate serve: the config at DIR does not load: <reason>` to standard error, where the reason
names the file at fault, and exits `1` without listening, so a broken pack update never starts a
server that answers `/healthz` and then fails every check. A `--config` that is not a folder exits
`1` too.

Once it listens, it prints one line, `silverplate serve: listening on ADDR:PORT`, with the port it
got. If it cannot listen, it prints `silverplate serve: cannot listen on ADDR:PORT: <reason>` to
standard error and exits `1`.

It speaks MCP's Streamable HTTP without sessions: each POST carries one JSON-RPC message and gets
a JSON reply, never a server-sent event stream. `/mcp` is for direct use; each place the server is
listed has a path of its own, `/mcp/chatgpt`, `/mcp/claude`, `/mcp/playmcp` and
`/mcp/marketplace`, so that each is counted and limited on its own.

| Request | Answer |
|---|---|
| `POST /mcp` or `POST /mcp/<listing>`, a JSON-RPC request | `200`, `Content-Type: application/json`, the reply |
| the same, a notification or a response | `202`, no body |
| a body that is not UTF-8, not JSON, a JSON array (a batch) or not an object | `400`, a JSON-RPC error with `id` `null` (`-32700` or `-32600`) |
| an `MCP-Protocol-Version` header other than `2025-11-25` or `2025-06-18` | `400`, `unsupported MCP-Protocol-Version` |
| a body over 1 MiB (1,048,576 bytes) | `413` |
| over `--path-limit` on that path, or `--total-limit` in all, in the current minute | `429`, `Retry-After: 60` |
| `--max-busy` requests already being answered | `503`, `Retry-After: 1` |
| `GET`, `DELETE` or another method on an MCP path | `405` |
| `/mcp/` followed by anything but a listing above, or any other path | `404` |
| `GET /healthz` | `200`, `ok` |

It issues no `Mcp-Session-Id`, and ignores one a client sends. It does not check `Accept`, and
a request without `MCP-Protocol-Version` is served. It does not check `Origin` either: that check
stops a web page from reaching a server on the visitor's own computer, but this server is public,
holds no credentials and keeps nothing per user, so a page that reaches it gains nothing a direct
request would not.

The limits count requests in fixed one-minute windows from the start, in memory, per path and in
total, never per caller: the users of one AI app all reach the server from that app's addresses.
A request they refuse takes no place in the minute. Raise a limit with its option.

A check of a large draft takes much more time and memory than a usual one: a draft near the 1 MiB
limit can take a second or more and tens of megabytes. So at most `--max-busy` MCP requests are
answered at once, on all paths together. One that comes when all are busy gets `503` at once,
with `Retry-After: 1`; it does not wait in a queue. It is turned away before the limits are
asked, so it takes no place in the minute either. A check keeps its place until it ends, even if
the caller has hung up.

The hosted mode leaves out everything that belongs to one writer's computer. It offers
`check_text` (with `text`, `format`, `packs` and `language`), `writing_guide` (with `packs` and
`language`) and the `golden_apple` prompt (with `packs` and `language`), and none of the other
tools. It reads the lists of the config folder it is given and nothing else: no packs repo
(`SILVERPLATE_PACKS_*` is ignored), no personal rows, no `.silverplate.toml`, no reader. It keeps
no record, whatever `SILVERPLATE_RECORD` says, and its instructions to the AI say that it keeps no
text. A caller who names an unknown pack is told the packs it can choose; where the local server
names its `config.toml` (when no pack is chosen by name), the hosted one says "this server's
packs".

Standard output carries only the listening line and the counts lines below, and standard error
only fixed messages. Nothing a request carries is written to either: not its body (the draft and
the other arguments), headers, path or query string, and not the caller's address. A crash prints
only `silverplate serve: internal error`, and the request it happened in gets `500`.

### Reach counts

The server counts, per day and per path, how the checker is used, so that the operator can see
which listing people come through. The counts are kept in memory only. Every `--counts-every`
seconds it prints to standard output a line for each path whose counts changed since its last
line, one JSON object per line:

```json
{"counts":"2026-12-08","path":"chatgpt","since":"2026-12-08T20:45:18+09:00","checks":2,"guides":1,"prompts":0,"refused":0,"findings":{"replace: deep dive":2,"unexplained: MTBF":2}}
```

| Field | Meaning |
|---|---|
| `counts` | The day in Korea (UTC+09:00 all year), `YYYY-MM-DD`. |
| `path` | The listing's name (`chatgpt`, `claude`, `playmcp` or `marketplace`), or `direct` for `/mcp`. |
| `since` | When this run of the server started, in Korea, to the second: the same in every line of one run. |
| `checks` | Successful `check_text` calls; one that ends in a tool error (`isError`) is not counted. |
| `guides` | Successful `writing_guide` calls. |
| `prompts` | Successful `prompts/get` calls. |
| `refused` | Requests on the path answered `429` (either limit) or `503` (all busy). |
| `findings` | For each finding of those checks, `"<kind>: <term>"`, counted. |

The numbers are the running totals of one run for the day, so a path's last line of a day in a
run holds that run's counts for the day. Each run starts from zero: a redeploy, a restart after a
crash, or a second server running at the same time is a run of its own, with its own `since`. So a
day's total for a path is the sum, over the runs that printed lines for it that day (each
distinct `since`), of each run's last line for that day. When the day changes in Korea, each path
whose last line is out of date gets one more line for the old day, and the counts start again from
zero. A refused request gives its path a line, even when nothing else on it was counted. Nothing
else is counted: no other method (`initialize`, `tools/list`, ...) and no other refused request
(`400`, `404`, `405`, `413`).

On SIGTERM, which is how a container host stops a server, or on SIGINT, it stops taking new
connections and waits up to 5 seconds for the requests being answered; those that end in that
time get their answers and are counted. Then it prints a line for each path with any count that
day and exits `0`. A request still being answered after the 5 seconds is cut off and not counted.
Give the server more than 5 seconds between SIGTERM and SIGKILL (Docker's default is 10). A process
killed in a way it cannot catch, such as SIGKILL, loses the counts since the last lines.

A counts line holds only the day, the start of the run, the path's fixed name, numbers, and each
finding's kind and term. The term is the list row's term as the list writes it, or a markup marker such as `**`;
the words around it, the other arguments and anything about the caller are never counted.

### The container image

`deploy/hosted/Dockerfile` builds the server together with the free packs. The packs come from
the packs repo, which must have no uncommitted changes (only approved, committed rows go out).
`scripts/hosted-config.py` copies the free packs (the default list and the `public` pack, and
nothing else: no readers, no personal rows) into `deploy/hosted/config/`, which git ignores, and
writes its `config.toml`; it exits `1` for uncommitted changes, a missing pack or a symlink, and
`2` for a usage error or an `--out` that exists. Without a packs repo, copy the `lists/` folder of
this repository to `deploy/hosted/config/` instead:

```sh
python3 -I scripts/hosted-config.py --packs-repo DIR --out deploy/hosted/config
docker build -f deploy/hosted/Dockerfile -t silverplate-hosted .
docker run -d --rm -p 8080:8080 silverplate-hosted
```

The image holds only the binary and that config folder, runs as user `65534` and listens on
port 8080. The packs are part of the image, so updating a pack means building the image again
and redeploying it.

## Word lists

A list is a UTF-8 CSV file with a header row:

```csv
term,regex,gloss,action
deep dive,,detailed review,replace
MTBF,,mean time between failures,explain
```

| Column | Meaning |
|---|---|
| `term` | The word. Rows with an empty term are skipped. |
| `regex` | Optional pattern used instead of the plain term. |
| `gloss` | What to say instead, or what the term means. |
| `action` | `replace`, `keep` or `explain` (the default). |
| `source` | Optional provenance of the row; the editor shows it as `from:`. |
| `audience` | Optional: `management`, `engineer` or empty (everyone). |
| `scope` | Optional: `raw`, or empty (the prose). |

By default a row is matched against the prose: links reduced to their text, with code spans and
URLs removed. A `raw` row is matched against the whole line as written, code spans, link targets
and HTML attributes included. Use it for a pattern about paths, such as a `.md` reference that
should be a PDF link. A `keep` row does not cover a `raw` row.

A row with no `audience` applies to every reader. A `management` row is left
out for an engineer reader and an `engineer` row for management (the default).
Each list is cut to the reader's audience before the lists merge, so a row
that is cut never replaces an earlier row for the same word.

`keep` marks a word that is fine as written: a `keep` row is matched like any
other, and it silences findings from other rows inside its matches. When
several lists are loaded, a later list wins for the same word (ASCII case
ignored): its rows for that word replace every earlier row for it, at the
first such row's position, instead of adding more. A later list's own
duplicates for a word are all kept, in order.

## Personal rows

A personal row is a correction of your own: you disagree with a finding, and the row
makes the next check agree with you. The files are CSV, with the same columns as a list:

- `<config>/personal/terms.csv` holds rows for all writing.
- `<config>/personal/readers/<id>.csv` holds rows for one reader.

`<config>` is the config folder (see Configuration). A file keeps every other byte it had when a
row is added or removed, so you can edit it by hand. A personal row holds no sentence. The
folder holds only these files and the packs of your own (below): the lock taken while one is
changed is `personal.lock` in the state folder (see "The record"). A term is written without
the spaces around it.

Personal rows load after every other list, the register's included, so a personal row
replaces the rows of the same term (ASCII case ignored). A row with an empty `regex` takes the
`regex` and `scope` of the row it replaces, so "use 측정하다" matches what the old row matched; a
term no list has is matched as written. The reader's file loads after `terms.csv`.
They load only when the default packs load (not with `--no-default-terms` or
`default_packs = false`), and they also change the writing guide's "Words" list.

### Packs of your own

A pack of your own is a set of personal rows for one audience, such as a blog or a talk. Its
rows apply only to a check that names the pack in `packs`; every other check is as it was.
The AI apps make and change these packs through the MCP tools (`add_personal_row` with
`pack`, `list_packs`, `list_personal_rows`, `remove_personal_row`).

- **Where it is:** `<config>/personal/packs/<id>/`, holding `pack.toml` (the id as `name`,
  the name you gave as `display_name`, and `lists = ["terms.csv"]`) and `terms.csv`, with
  the columns of a personal list.
- **The id:** lowercase Latin letters, digits, `-` or `_`, starting with a letter or a digit.
  The name is one line of up to 60 characters, in any language.
- **Making and removing:** the first row makes the pack; removing its last row removes the
  pack, and the folder too when nothing else is in it. A `pack.toml` you wrote or changed
  by hand is never removed: that pack stays, with no rows.
- **The order:** the packs of your own that a check names load last of all, after your
  personal rows, in the order named. So when your rows for all writing say "use 장비" and
  your blog pack says "keep", a check with the blog pack keeps the word.
- **Either language:** a pack of your own has no language; it serves Korean and English
  documents.
- **The rows' file:** only `terms.csv` is read. A `pack.toml` that names another file gets
  a warning, and that file is not read.
- **An id the word lists take later:** if an update of the word lists brings a pack with
  the id of one of yours, yours is still the one used, and the check says so in a warning.
- **With `default_packs = false` or `--no-default-terms`:** your personal rows do not load,
  but a pack of your own that the check names does.

In the record, a row of a pack of your own has the scope `pack:<id>`.

## The record

Each check is written to `$XDG_STATE_HOME/silverplate/record.jsonl`, else
`~/.local/state/silverplate/record.jsonl`, one JSON line per check. A line holds a hash of
the document's name, the lists' fingerprints, ids, counts and a time. **It never holds the
text of a draft.** The only text it can hold is the optional `--sentence` (or the `sentence` of
`add_personal_row` and `suggest_term`) given with a personal row, and that stays on this
computer. Adding or removing a personal row is a line too. A row's `--document` (or the
`document` of `add_personal_row`) counts under the name when a check was recorded under that
name, else under the file when it names one, else under the name. The record is readable by you only.
The state folder must be an absolute path: with a relative `XDG_STATE_HOME`, or with neither it
nor `HOME` set, nothing is recorded and a warning says so.

A check of an unchanged file against unchanged lists is not written again. The lists'
fingerprints include the silverplate build: after an install that changes the program, the next
check of each document is written again, and what the new build no longer finds counts as
"lists changed", not as accepted. The editor
server records on open and save only. To switch recording off, give `--no-record`, or set
`SILVERPLATE_RECORD=0` for every entry point. `silverplate record` reads the file.

A line can also hold `model` (see `silverplate check --model`) and `chars`, the length of the
checked text in characters. Both are left out when unknown. `SILVERPLATE_MODEL` sets the model
for `silverplate check` and the MCP server when none is given; `silverplate report` reads them.

## Readers

A reader is a pack kept at `readers/<id>/` in the config folder, with its own
`pack.toml` (`name`, `lists`, and optionally `display_name`, `guide`,
`management_guide`, `engineer_guide`, `audience`, `history` and `language`) and
CSV lists. `check --reader ID` loads it after every other list but the rows of
chosen packs, even with `--no-default-terms`, so its rows win for a shared word: a
`keep` row there silences a default finding for that reader. An unknown id stops with exit 2.
The reader's `pack.toml` may also set `audience = "management"` (the default)
or `"engineer"`; any other value is an error, and `audience` in a pack that is
not a reader's is an error too. `history = "history.md"` names a file of corrections from
earlier documents for that reader; the `golden_apple` prompt and `writing_guide`
carry it after the guidance as "Correction history", with its own budget of
3,000 characters (a warning past it). `history` in a pack that is not a reader's
is an error, a missing history file is an error naming it, and a blank one is
left out with a warning.
A reader id matches `^[a-z0-9][a-z0-9_-]*$`; a folder with any other name (for
example `CFO` or `반도체 리더`) is skipped, and `display_name` carries a name in
any language. A pack, a reader's included, that names lists must load at least one row
from them, guide or not; `lists = []` with a guide is a guide-only pack, and a
pack with neither rows nor a guide is an error.

## Skipping text

Code fences, Org blocks, drawers, Org keyword (`#+`) and comment lines are never
checked. In Markdown and plain text, YAML front matter opened by `---` on the
first line and closed by `---` or `...` has its keys, list dashes, YAML comments
and single-word ASCII values (tags, slugs, dates, codes) blanked, while titles,
descriptions and multi-word items are still checked. Two more kinds of text are
left out:

- Text between a `silverplate: off` marker and the next `silverplate: on`. A
  marker sits on a line of its own: `<!-- silverplate: off -->` in Markdown,
  plain text and HTML, and `# silverplate: off` in Org (in Markdown a
  `# silverplate: off` line is a heading, not a marker). A marker inside a code
  fence or Org block is code. An `off` with no `on` skips to the end of the
  document, and the check says so with one information finding (`skip-marker`,
  kind `markup`) on the `off` line.
- A section whose heading is, whole, `출처`, `참고 자료`, `Sources` or
  `Bibliography` (any case, one trailing colon allowed), up to the next heading
  of the same or a higher level. A heading that only contains the word, such as
  `오차의 출처`, is checked. Headings containing `부록`, `참고 문헌`,
  `참고문헌`, `대조 기준`, `기술 담당자용`, `Appendix` or `References` are
  skipped as before.

## Packs repo and shared lists

This is optional, for a team that keeps one set of lists in a private GitLab project. By default
the lists are read from the config folder on each PC. To share one
set of lists, keep them in a private GitLab project (the packs project) and set
environment variables. `check`, `lsp` and `mcp` then read a local copy of that
project.

| Variable | Meaning |
|---|---|
| `SILVERPLATE_PACKS_URL` | The project's web address: `http(s)://host[:port]/<GROUP>/<PACKS-PROJECT>`. No `?query`, `#fragment` or `user:pw@`. |
| `SILVERPLATE_PACKS_TOKEN` | The access token. Set it together with the URL; one without the other is an error, never a silent local mode. |
| `SILVERPLATE_CACHE_DIR` | Where copies live. Default: `$XDG_DATA_HOME/silverplate`, else `$LOCALAPPDATA/silverplate`, else `~/.local/share/silverplate`. |
| `SILVERPLATE_PACKS_OFFLINE` | `1` means copy-only mode (see below), `0` off; any other value is an error. |
| `SILVERPLATE_CURL` | Path of the `curl` program (default `curl`). |

Neither URL nor token set is local mode: the config folder is read as before.
With both set (remote mode), the copy replaces the config folder: the lists, the
packs and the readers all come from it, and the local config folder is not
read. A project's `.silverplate.toml` and `.jargon-terms.csv` still work.
The program talks to GitLab through `curl`, so `ALL_PROXY` and `NO_PROXY` pass
through to it.

### The packs project

The project mirrors the config folder: a `config.toml`, `packs/<name>/` and
`readers/<id>/`, with the same files as described under Configuration and
Readers (`pack.toml`, CSV lists, `guide`, `management_guide`, `engineer_guide`,
`lists = []` for a guide-only pack, the `audience` column and a reader's
`audience`). The branch is `main`. Run `silverplate packs verify DIR` on a
checkout before you commit; it checks that the config and every reader load.
It does not apply the limits that `packs sync` applies to a new commit (500
list files, 2 MiB a file, safe paths).

### The copy

Each commit is stored whole under `snapshots/<commit>/` in the cache folder,
and `CURRENT` says which one is in use, when its files were fetched and when
GitLab last confirmed `main`. A new commit is checked before it is used.

`silverplate packs sync` asks GitLab now and prints one of:

- `up to date: <short> (checked <date>)`
- `updated to <short> (<n> files changed)`
- `GitLab not reachable; using the copy from <date>`, with the reason on
  standard error.
- `kept the copy from <date>`, with a warning on standard error (see below).

All four exit `0`. An error (no copy and no GitLab, a refused token, a bad
setting) exits `2`.

When GitLab cannot be reached, the copy is used and every result carries a
warning with its date: `word lists from <date> (GitLab not reachable ...)`. The
date is the last time GitLab confirmed `main`. With no copy at all it is an
error.

A new commit is held back, and the previous copy stays in use with a warning
on every result, when it does not load, has more than 500 list files (`config.toml`, `packs/`, `readers/`), has a file over
2 MiB, or has a file path that climbs out of the folder (in the tree, or named in
`config.toml` or a `pack.toml`: only plain relative names, no `.` or `..`). With no copy yet, the
same problems are errors. A refused token is always an error. `check` and the MCP server ask GitLab on every call while it answers; the
editor server asks at most once in 5 seconds. After an outage, every
long-running server (editor and MCP) leaves GitLab alone for 30 seconds.

`silverplate packs status` shows the project, the commit and the dates.

### A PC that cannot reach GitLab

On such a PC set `SILVERPLATE_PACKS_OFFLINE=1`. No URL or token is needed.
GitLab is never contacted, the newest copy is used, and every result warns
`word lists from <date> (copy imported by hand; GitLab is not used on this PC)`.
`packs sync` exits `2` there and points to `packs import`.

On a PC that has a copy, `silverplate packs export OUT` copies it into an
empty folder. Carry the folder across (AirDrop, a USB stick), then run
`silverplate packs import DIR` on the other PC. The import is checked like a
new commit, and an older export never replaces a newer copy. With no copy, the
tools say to run `packs import`.

### The token

Use a project access token on the packs project, role Reporter, scope `api`
(creating issues needs it). Keep it in the operating system's secret store and
export it from there; never write it in a file. It is not printed in any result,
warning or error.

When `SILVERPLATE_PACKS_URL` is `http://`, anyone on the network can read the token, and anyone who can alter a reply can alter the lists, which become guidance for a model and are not signed.

## Configuration

Packs are folders that hold lists. The default packs come from
`config.toml` in the config folder: `$XDG_CONFIG_HOME/silverplate/`, or
`~/.config/silverplate/` when that variable is unset. Without that file,
`check` stops with an error unless you pass `--no-default-terms`.

`config.toml`:

```toml
# Pack folders, relative to the config folder.
default_packs = ["packs/demo"]
named_packs = ["packs/howto"]   # optional; packs chosen by name
```

A pack in `named_packs` is not loaded by default. A writer adds its guidance by its id, the last
part of its path (`howto`), with the `packs` argument of the `golden_apple` prompt and the
`writing_guide` tool, and a folder chooses it with `chosen_packs` in `.silverplate.toml` (below).
It may carry rows as well as guidance: they load only when the pack is chosen, after every other
list, the reader's included, so they win for a shared word. Its `greeting` and `farewell` are not
read. An id is lowercase letters, digits, `-` and `_`. It may be named only once, and a path may
not be in both lists.

`register = true` in a named pack's `pack.toml` marks it as a register, the kind of writing a
document is in. At most one register applies per language: choosing two for the same language is an error
naming both. A folder or caller may choose one Korean and one English register, and a
register the writer chooses replaces only the folder's register in its own language. The register's rows load after the
other chosen packs' rows, so the document's register wins for a shared word; its guidance stays
in the order chosen. `register` in any other `pack.toml` (a default pack, a project pack or a
reader) is an error.

`language = "ko"` or `"en"` in any `pack.toml` (a default, project or named pack, or a reader)
says which documents the pack is for; without it the pack is for both, and any other value is an
error. For a document in the other language the pack loads nothing: no rows, guides, history,
greeting or farewell, and a register so left out is not in effect. A reader keeps its name and
audience. A named pack chosen by the caller for a document in the other language gets a warning;
one the folder chose drops out silently, since a folder may hold documents in both languages.
Lists outside packs (`terms`, `.jargon-terms.csv`, `--terms`) are for both.

`check` tells a document's language from its own text: Korean when Hangul syllables are at least
20% of its letters (Hangul syllables plus ASCII letters), English otherwise. Only the prose it
checks counts, not code, and a text with no letters counts as Korean. `language` in
`.silverplate.toml` names the language of the folder's documents instead.

`packs/demo/pack.toml`:

```toml
name = "demo"
lists = ["terms.csv"]      # CSV files in this folder; named lists must hold terms (lists = [] for a guide-only pack)
guide = "guide.md"         # optional; writing guidance for the golden_apple prompt
management_guide = "management.md"  # optional; used only when the document's audience is management
engineer_guide = "engineer.md"      # optional; used only when the audience is engineer
greeting = "hello!"        # optional; printed first on a terminal
farewell = "bye!"          # optional; printed last on a terminal
language = "ko"            # optional; "ko" or "en": the documents this pack is for (default: both)
public = true              # optional; lets `silverplate report` name this pack (config.toml packs only)
```

`public = true` in a `pack.toml` lets `silverplate report` name the pack and its most fired
words. It counts only for a pack listed in `default_packs` or `named_packs` in `config.toml`;
in any other place it is ignored. Without it, or with `public = false`, the pack is counted as
"personal" in the report. The four free packs carry the key. A pack of your own (a folder under
`personal/packs`) is never named: `public = true` has no effect there, and a pack of your own
whose id equals a public pack's id is counted as "personal" too, never under that id.

`.silverplate.toml` in the folder where you run `silverplate` (all keys optional;
paths are relative to that folder):

```toml
default_packs = false      # false: ignore config.toml
packs = ["packs/demo"]     # extra pack folders
terms = ["extra.csv"]      # extra CSV lists
chosen_packs = ["howto"]   # ids of packs chosen by name (named_packs in config.toml)
language = "ko"            # "ko" or "en": the folder's documents are in this language
```

`chosen_packs` chooses packs by name for this folder, as `check --pack`, `guide --pack` and the
MCP `packs` argument do (`packs` in this file names pack folders instead); `guide` reads this file from the
current folder, and the MCP guide from `project_dir`. The folder's packs come before the ones the
caller chooses, and an id chosen twice counts once. An unknown id is an error that starts with the
path of this file, as is a second register.

A `.jargon-terms.csv` file in the same folder is added as one more list.
Lists load in this order: default packs, project packs, project lists,
`.jargon-terms.csv`, each `--terms` file, the reader's lists, the rows of
each chosen pack (the register's last), your personal rows
(`personal/terms.csv`, then `personal/readers/<id>.csv`, when the default packs
load), and finally the packs of your own that the check names
(`personal/packs/<id>/terms.csv`). Unknown keys in `config.toml`, `.silverplate.toml` and a loaded pack's
`pack.toml` are reported on standard error and ignored, so a misspelt key such
as `managment_guide` shows up.
