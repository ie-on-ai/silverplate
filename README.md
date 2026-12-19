# silverplate

[한국어](README.ko.md)

> A word fitly spoken is like apples of gold in pictures of silver. (Proverbs 25:11)

<a href="https://youtu.be/oLXFCKKljnk"><img src="https://i.ytimg.com/vi/oLXFCKKljnk/maxresdefault.jpg" width="480" alt="silverplate in 80 seconds: the video with music on YouTube"></a>

**For each purpose, your AI checks its answer against the words you chose and fixes it before it
answers.** Set the words to use and the words to avoid for each kind of writing, such as a résumé,
interview notes, a blog or a report, and the AI checks its draft against those lists and fixes what
they flag before it replies.

silverplate checks Korean and English drafts on your computer against word lists for a named
reader. You keep lists of words to replace, terms to explain at first use, and words to keep as
written, and you can build packs of your own for each audience you write to. Before you draft,
silverplate gives you, or the AI assistant you write with, the writing guidance and word lists for
that reader. After you draft, it checks the text line by line against the same lists and says what
to change and which rule asked for it. It reads Korean and English in Markdown, Org, HTML, plain
text and JSON.

Everything runs on your computer with no AI model and, by default, no network connection (see
Privacy below). A clean check covers
only the words in the active lists: silverplate does not judge grammar or facts, does not claim a
measured gain in reader understanding, and is not a tool for evading AI detectors.

It comes as a Claude Desktop extension for Macs with Apple chips (no Terminal needed) and as one
program, `silverplate`, for macOS, Linux and Windows, with a command-line checker, an editor server
(LSP) and an MCP server for AI apps such as Claude Code and Claude Desktop.

## Ask in normal words

Once silverplate is connected to your AI app (see [Install in Claude Desktop](#install-in-claude-desktop-macos-apple-chips)
or [Connect your AI app](#5-connect-your-ai-app)), ask in your own words, in Korean or English:

| You say | What happens |
|---|---|
| "이력서 작성 중인데, 검토해줘" (I am writing my résumé; please review it.) | The AI checks the draft with silverplate. The free lists flag stock openings and closings, empty frames and stiff, translated-sounding phrasing, and the AI rewrites those lines in plainer words. The facts in the résumé stay yours to check. |
| "면접 준비를 위한 내용인데 확인해줘" (These are notes for an interview; please check them.) | The same check, so that the answers you prepare say what you mean in plain words rather than stock phrases. |
| "블로그 작성용인데, 너무 어려운지 확인해" (This is for my blog; check whether it is too hard.) | silverplate flags the words in your lists that the reader may not know: words to replace, and terms to explain at their first use. When you say a word is too hard for your blog's readers, the AI shows the row it would add to a pack of your own for the blog, and adds it after you agree. |
| "보고서를 평소 내가 사용하는 단어들 기준으로 수정해" (Revise this report with the words I usually use.) | Your personal rows hold the words you use: words to keep as written, and words to use instead. The AI checks the report against them and revises it. When you correct a word, the AI shows the personal row it would add, adds it after you agree, and the next check uses it. |

silverplate checks only the words in the active lists; the rest of the review is the AI's own.

## Privacy

silverplate runs locally on your computer and needs no AI model. In the Claude Desktop extension
and in the default local setup, it makes no network connection and sends no draft, sentence, pack
row or usage data anywhere. (An optional team mode for self-hosted setups, described in the
reference, reads shared lists from a GitLab project and can send word suggestions there, each with
an example sentence.)

Each check adds a line to a local record (`$XDG_STATE_HOME/silverplate/`, by default
`~/.local/state/silverplate/`, on Windows `%USERPROFILE%\.local\state\silverplate\`): the document's path or the name you gave it, a hash of the
checked text, the reader and packs in use, and for each list row that matched, its term and how
many times it matched. With it you can see later which findings you accepted and which you
overrode. It never holds the text of your drafts; besides list terms, the only words it can hold
are those of a personal row you add: its term, the words to use instead and the example sentence.

## Status

Version `0.2.0`. The program is built and tested for five systems: macOS on Apple chips and on
Intel, Linux on x86_64 and arm64, and Windows on x86_64 (see
[Download the program](#download-the-program-macos-linux-windows)). The Claude Desktop extension
(`silverplate.mcpb`) is for Macs with Apple chips only; on Intel Macs, Linux and Windows, connect
the program to your AI app by hand (see [Connect your AI app](#5-connect-your-ai-app)). An AI app
moves to a newer program by itself on macOS and Linux only; on Windows, restart the AI app after
an update.

## Install in Claude Desktop (macOS, Apple chips)

1. Download `silverplate.mcpb` from the
   [Releases](https://github.com/ie-on-ai/silverplate/releases) page. Each release also publishes
   `SHA256SUMS` so you can verify the file before installing (see
   [Download the program](#download-the-program-macos-linux-windows)).
2. Double-click `silverplate.mcpb` and click **Install** in Claude Desktop. Claude Desktop warns
   that the extension gets access to your computer and that its developer has not been verified by
   Anthropic; this is shown for every extension installed from a file.
3. In a new conversation, ask Claude to check a draft with silverplate, or to create a pack of your
   own for an audience you name (for example, a talk or a report to one team).

Your own packs and personal rows live in `~/.config/silverplate/personal/` on your computer,
separate from the extension's bundled free lists.

- **Updating:** an extension installed from a file does not update itself, and Claude Desktop does
  not install a newer file over it. Download the new `silverplate.mcpb` from Releases, remove the
  extension in Claude Desktop's settings, then install the new file. This replaces the bundled free
  lists and leaves your own packs untouched.
- **If you set silverplate up by hand before:** remove the `silverplate` entry from
  `claude_desktop_config.json` first. When both have the same name, Claude Desktop runs the one set
  up by hand and the extension does not start.
- **Uninstalling:** removing the extension in Claude Desktop leaves `~/.config/silverplate/personal/`
  in place, so your own packs are kept.

## The free lists

The `lists/` folder holds four free lists, all loaded by default and also bundled inside the
Claude Desktop extension. They are general lists that suit most writers; the words particular to
you or your field belong in packs of your own (see "Install in Claude Desktop" above).

- `ai-habits` — Korean readability: empty frames, stock openings and closings, double passives and
  stiff translationese particles.
- `ai-habits-en` — English readability: empty frames, stock openings and closings, inflated
  phrasing and chat leftovers.
- `plain-en` — plain English replacements for wordy words and phrases.
- `markup` — keeps reference entries (`[n] ...`) unchecked so citations stay in their own language.

`lists/voice/` also holds starter synonym clusters (`ko.csv` and `en.csv`) for
`silverplate voice scan` and the MCP `scan_voice` tool, which scan your past writing offline to
find words you consistently prefer over common formal or AI substitutes and let you add approved
rows (with regular expressions for inflected forms) to a personal pack or to all writing.

Each row names the outside sources its idea came from; [CONTENT-LICENSE.md](CONTENT-LICENSE.md)
lists them. AI-writing habits are one list among several, aimed at clearer prose for human readers. A clean
result means only that no listed term was found. To propose a row or a fix for any free list, see
[CONTRIBUTING.md](CONTRIBUTING.md).

## Share a pack

A pack of your own is one folder in `~/.config/silverplate/personal/packs/`, named after the pack:
`pack.toml` names it and `terms.csv` holds its rows. silverplate writes both when you add a row,
for example when you tell Claude that a word is fine for one audience.

- **To share a pack,** publish its folder, for example in a GitHub repository of your own.
- **To use a shared pack,** copy its folder into `~/.config/silverplate/personal/packs/`. Then name
  it when you write for that audience: "check this with the talk pack" in Claude, or
  `silverplate check --pack talk draft.md` in a terminal.
- **To offer rows to everyone,** propose them for a free list by pull request (see
  [CONTRIBUTING.md](CONTRIBUTING.md)). The rows that people pick from shared packs become the
  golden apple: the words that fit their place, taken into the free lists.

A pack you share is public. Read its rows before you publish it, since packs often hold names and
words from your own work.

## Download the program (macOS, Linux, Windows)

Each release on the [Releases page](https://github.com/ie-on-ai/silverplate/releases) carries the
`silverplate` program built for five systems, ready to run without Rust or a C compiler:

| System | Archive |
|---|---|
| macOS 11 or later, Apple chips | `silverplate-v0.2.0-aarch64-apple-darwin.tar.gz` |
| macOS 11 or later, Intel | `silverplate-v0.2.0-x86_64-apple-darwin.tar.gz` |
| Linux, x86_64 | `silverplate-v0.2.0-x86_64-unknown-linux-musl.tar.gz` |
| Linux, arm64 | `silverplate-v0.2.0-aarch64-unknown-linux-musl.tar.gz` |
| Windows, x86_64 | `silverplate-v0.2.0-x86_64-pc-windows-msvc.zip` |

The Linux programs are linked statically, so they run on any distribution, and the Windows program
carries the C runtime, so it needs no Visual C++ Redistributable. Each archive holds the program,
this README and its Korean version, the licenses, `docs/reference.md`, the four free lists in `lists/`, and
`THIRD-PARTY-LICENSES.md` (the notices of the libraries built into the program and, in the Linux
archives, of musl, the C library linked in). The
[release workflow](.github/workflows/release.yml) builds each one on a GitHub-hosted machine of its
own system, after the tests have passed there, and runs it from the archive before the release.
`SHA256SUMS` gives the SHA-256 of each file.

On macOS and Linux, with the archive and `SHA256SUMS` in one folder:

```sh
shasum -a 256 -c SHA256SUMS --ignore-missing   # macOS; on Linux: sha256sum -c SHA256SUMS --ignore-missing
tar -xzf silverplate-v0.2.0-aarch64-apple-darwin.tar.gz
cd silverplate-v0.2.0-aarch64-apple-darwin
./silverplate --version
./silverplate check --lists-dir lists README.md
```

On Windows, in PowerShell:

```powershell
Get-FileHash -Algorithm SHA256 silverplate-v0.2.0-x86_64-pc-windows-msvc.zip   # compare with its line in SHA256SUMS
Expand-Archive silverplate-v0.2.0-x86_64-pc-windows-msvc.zip -DestinationPath .
cd silverplate-v0.2.0-x86_64-pc-windows-msvc
.\silverplate.exe --version
.\silverplate.exe check --lists-dir lists README.md
```

The program is not signed. When macOS will not open `silverplate` because it cannot check it for
malicious software, remove the mark the download left: `xattr -d com.apple.quarantine silverplate`.
When Windows SmartScreen stops the program, choose "More info", then "Run anyway".

Put the program in a folder on your `PATH` to run it as `silverplate`, then continue with step 2
below; the archive's `lists` folder is the one to copy there or to pass with `--lists-dir`.

## Getting started from source (CLI, LSP and AI apps)

### 1. Install

To skip building, download the program instead (see above).

Install Rust from <https://rustup.rs> if you do not have it, then open a new terminal so that
`cargo` is on your `PATH`. silverplate builds with the latest stable Rust: if your Rust came from
rustup earlier, run `rustup update` first. On Linux the build also needs a C linker; if `cc` is
missing, install `build-essential` (Debian, Ubuntu) or `gcc` (Fedora). Then:

```sh
git clone https://github.com/ie-on-ai/silverplate
cd silverplate
cargo install --path . --locked
```

This puts `silverplate` in `~/.cargo/bin`.

To update, run the same `cargo install` again. On macOS and Linux, AI apps that already run
silverplate move to the new version by themselves before their next check; on Windows, restart the
AI app. An editor shows a message asking you to restart silverplate there.

### 2. Add word lists

The `silverplate` program itself ships no built-in list: it reads word lists from your config
folder (or from `--lists-dir`). To start with the small example config (one small pack for English
and one for Korean), copy `examples/config/`:

```sh
dir="${XDG_CONFIG_HOME:-$HOME/.config}/silverplate"
[ -e "$dir/config.toml" ] || { mkdir -p "$dir" && cp -R examples/config/. "$dir/"; }
```

On Windows the config folder is `%USERPROFILE%\.config\silverplate` (or
`%XDG_CONFIG_HOME%\silverplate` when that variable is set). In PowerShell:

```powershell
$dir = "$env:USERPROFILE\.config\silverplate"
if (-not (Test-Path "$dir\config.toml")) { New-Item -ItemType Directory -Force $dir | Out-Null; Copy-Item -Recurse examples\config\* $dir }
```

To use the four free lists instead, copy `lists/` into that folder, or
pass `--lists-dir /path/to/silverplate/lists` to `silverplate check`, `silverplate lsp` or
`silverplate mcp`. If the config folder already has a `config.toml`, the command above leaves
your config as it is.

### 3. Run your first check

Inside the cloned `silverplate` folder, with the example config in place, check the two sample
drafts:

```text
$ silverplate check examples/draft-en.md
examples/draft-en.md:3: unexplained: MTBF → mean time between failures
examples/draft-en.md:8: replace: deep dive → detailed review
examples/draft-en.md:8: replace: bandwidth → time (we have no bandwidth → we have no time)
examples/draft-en.md:9: replace: touch base → talk briefly or meet
```

```text
$ silverplate check examples/draft-ko.md
examples/draft-ko.md:3: replace: 금번 → 이번
examples/draft-ko.md:3: unexplained: MTBF → 평균 고장 간격
examples/draft-ko.md:6: replace: 스펙 → 사양
examples/draft-ko.md:8: markup: ** → 강조가 적용되지 않는다: 문장부호를 표시 밖으로 옮기거나("**정답**"을), 표시 뒤를 띄우거나, _ 대신 *를 쓴다
examples/draft-ko.md:8: replace: 시건 → 잠금 (시건장치 → 잠금장치)
```

Each line is `file:line: kind: term → what to write instead`. The command exits with `1` when it
finds something, `0` when the draft is clean, and `2` when it cannot run, for example when the file
does not exist.

"Network bandwidth" in the English draft and "스펙트럼" in the Korean one are not reported: the
example packs mark them as fine as written (keep rows), so the rows for "bandwidth" and "스펙" leave
them alone.

### 4. Read a finding

- `replace`: the list says to use other words. Use the suggestion, then reread the sentence.
- `unexplained`: a term the reader may not know, used without its meaning. At its first use, write
  the plain words with the term after them: mean time between failures (MTBF).
- `markup`: the formatting will not show as you meant. Markdown does not end bold when the closing
  `**` follows a punctuation mark and comes right before a letter, as in `**"예방 정비"**입니다`, so
  the reader sees the asterisks. Move the quotation marks outside: `"**예방 정비**"입니다`.
- `markdown-leak`: Markdown bold (`**`) left in an Org or HTML file, where it shows as asterisks.

If you disagree with a finding, see step 6.

### 5. Connect your AI app

The MCP server gives an AI app the writing guide, the checks, your own packs, and your personal
rows and record as tools.

Claude Code:

```sh
claude mcp add --scope user silverplate -- "$(command -v silverplate)" mcp
```

On Windows, give the program's full path instead, for example
`claude mcp add --scope user silverplate -- C:\Tools\silverplate.exe mcp`.

Claude Desktop (macOS) without the `.mcpb` extension starts servers without your shell's `PATH` and
does not expand `~`, so it needs the absolute path. Run `command -v silverplate`, put the path it
prints in the `silverplate` entry of
`~/Library/Application Support/Claude/claude_desktop_config.json`, and restart Claude Desktop:

```json
{
  "mcpServers": {
    "silverplate": { "command": "/absolute/path/to/silverplate", "args": ["mcp"] }
  }
}
```

If the file already has an `mcpServers` section, add the `silverplate` entry inside it. On Windows,
the file is `%APPDATA%\Claude\claude_desktop_config.json`, and the path in it is written with
doubled backslashes, such as `"C:\\Tools\\silverplate.exe"`. On Linux,
use Claude Code or another MCP app: any app that starts MCP servers over standard input and output
can run `silverplate mcp`.

Then ask, for example:

- "Write the weekly update for my manager from these notes, with silverplate's writing guide."
- "Check draft.md with silverplate and fix what it finds."

Without an AI app, `silverplate guide --language en` prints the same guidance.

### 6. Add your own words

The example lists are in your config folder, at `packs/example-en/terms.csv` and
`packs/example-ko/terms.csv`. Each row is `term,regex,gloss,action,source`: the word, an optional
pattern, what to write instead (or what the term means), and `replace`, `explain` or `keep`. Add the
words your readers stumble on; the next check uses them.

To keep a word that a list flags, without editing the list, add a personal row:

```sh
silverplate personal add MTBF --keep --all
```

## Your report

silverplate can turn your own record into a report for a period. It shows, for each model that wrote a first draft, how many words your lists caught per 1,000 characters, and how many of those were gone by your last check.

```sh
silverplate check --model claude-opus-5-5 draft.md
silverplate report --since 2026-12-16 --until 2026-12-31
```

If your checks ran in the Claude Desktop extension, add `--lists-dir` with the extension's `lists`
folder so that its free lists are named in the report.

The report is two files, `silverplate-report-<since>-<until>.md` and `.json`. You can commit them to a public repository if you want. Nothing is uploaded.

- Model names are the AI's own claim. silverplate does not verify them.
- The report never contains the text of a draft, document names or paths, content hashes, the words of your personal rows, list fingerprints, or the names of packs that are not marked public.
- Drafts differ between models, so read each number with its counts.
- silverplate checks your words against your lists. It is not a way to pass an AI detector, and the report does not say it is.

See [the report](docs/reference.md#silverplate-report---since-yyyy-mm-dd---until-yyyy-mm-dd---out-dir) in the reference.

## Where next

- [Readers](docs/reference.md#readers): word lists for one reader, such as an executive or a team lead.
- [Configuration](docs/reference.md#configuration): packs, packs chosen by name, and settings per folder.
- [Personal rows](docs/reference.md#personal-rows): your own corrections, live at the next check.
- [The record](docs/reference.md#the-record): what happened to each finding (`silverplate record`).
- [`silverplate lsp`](docs/reference.md#silverplate-lsp): findings in your editor (Emacs, Neovim).
- [The full reference](docs/reference.md).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Code is licensed under the MIT License; see [LICENSE](LICENSE). Word lists (`lists/`, `examples/`)
and documentation (`*.md`) are licensed under CC BY 4.0; see [CONTENT-LICENSE.md](CONTENT-LICENSE.md).
