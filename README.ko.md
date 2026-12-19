# silverplate

[English](README.md)

> 경우에 합당한 말은 아로새긴 은 쟁반에 금 사과니라. (잠언 25:11)

<a href="https://youtu.be/Itiu5X0kI_w"><img src="https://i.ytimg.com/vi/Itiu5X0kI_w/maxresdefault.jpg" width="480" alt="silverplate 소개 영상(80초): 음악이 함께 나오는 YouTube 영상"></a>

**목적에 맞춰 내가 정한 단어로, AI가 답변을 미리 점검하고 고친 뒤에 답합니다.** 이력서, 면접 준비,
블로그, 보고서처럼 글의 목적마다 쓸 단어와 피할 단어를 정해 두면, AI는 답하기 전에 그 목록으로 초안을
점검하고 지적된 곳을 고칩니다.

silverplate는 한국어와 영어 초안을 내 컴퓨터에서, 읽을 사람에 맞춘 단어 목록과 대조해 점검합니다.
바꿀 단어, 처음 쓸 때 풀어 쓸 용어, 그대로 둘 단어를 목록으로 관리하고, 글을 받는 대상마다
나만의 팩을 만들 수 있습니다. 쓰기 전에는 나 또는 함께 쓰는 AI 도우미에게 그 독자를 위한 작성
지침과 단어 목록을 알려 줍니다. 쓴 뒤에는 같은 목록으로 본문을 한 줄씩 점검하고, 무엇을 고칠지와
어느 규칙에 따른 것인지를 알려 줍니다. Markdown, Org, HTML, 일반 텍스트, JSON으로 쓴 한국어와
영어를 읽습니다.

모든 작업은 AI 모델 없이 내 컴퓨터에서 이루어지며, 기본 설정에서는 네트워크에 연결하지 않습니다
(아래 개인정보 참조). 점검 결과가 깨끗하다는 것은 사용 중인 목록의 단어가 없다는 뜻일 뿐입니다.
silverplate는 문법이나 사실을 판단하지 않습니다. 독자의 이해도가 얼마나 높아지는지 측정했다고
주장하지 않으며, AI 탐지기를 피하는 도구도 아닙니다.

Apple 칩 Mac용 Claude Desktop 확장 프로그램(터미널이 필요 없음)과, macOS·Linux·Windows용 프로그램
`silverplate` 하나로 제공됩니다. 이 프로그램에는 명령줄 점검기, 편집기 서버(LSP), 그리고 Claude
Code나 Claude Desktop 같은 AI 앱을 위한 MCP 서버가 들어 있습니다.

## 평소 말로 요청하기

silverplate를 AI 앱에 연결한 뒤에는([Claude Desktop에 설치](#claude-desktop에-설치-macos-apple-칩) 또는
[AI 앱 연결](#5-ai-앱-연결) 참조) 한국어나 영어로 평소처럼 요청하면 됩니다.

| 이렇게 말하면 | 이렇게 됩니다 |
|---|---|
| "이력서 작성 중인데, 검토해줘" | AI가 silverplate로 초안을 점검합니다. 무료 목록이 상투적인 서두와 맺음말, 내용 없는 틀, 번역한 듯 딱딱한 표현을 찾아내고, AI가 그 줄을 더 쉬운 말로 고쳐 씁니다. 이력서에 적은 사실은 직접 확인해야 합니다. |
| "면접 준비를 위한 내용인데 확인해줘" | 같은 점검을 거쳐, 준비한 답변이 상투적인 표현 대신 하고 싶은 말을 쉬운 말로 담도록 합니다. |
| "블로그 작성용인데, 너무 어려운지 확인해" | silverplate가 목록에 있는 단어 가운데 독자가 모를 수 있는 것을 찾아냅니다. 바꿀 단어와, 처음 쓸 때 풀어 쓸 용어입니다. 어떤 단어가 블로그 독자에게 어렵다고 말하면, AI가 블로그용 나만의 팩에 넣을 항목을 먼저 보여 주고, 동의하면 추가합니다. |
| "보고서를 평소 내가 사용하는 단어들 기준으로 수정해" | 개인 항목에는 내가 쓰는 단어가 들어 있습니다. 그대로 둘 단어와, 대신 쓸 단어입니다. AI가 보고서를 이 항목들과 대조해 점검하고 고칩니다. 단어를 고쳐 주면 AI가 추가할 개인 항목을 먼저 보여 주고, 동의하면 추가하며, 다음 점검부터 바로 쓰입니다. |

silverplate는 사용 중인 목록의 단어만 점검합니다. 나머지 검토는 AI가 스스로 합니다.

## 개인정보

silverplate는 내 컴퓨터에서 실행되며 AI 모델이 필요 없습니다. Claude Desktop 확장 프로그램과 기본
로컬 설정에서는 네트워크에 연결하지 않고, 초안, 문장, 팩의 항목, 사용 기록을 어디에도 보내지
않습니다. (직접 운영하는 팀용 선택 모드는 레퍼런스에 설명되어 있습니다. 이 모드는 GitLab 프로젝트에서
공유 목록을 읽고, 단어 제안을 예문과 함께 그곳으로 보낼 수 있습니다.)

점검할 때마다 로컬 기록(`$XDG_STATE_HOME/silverplate/`, 기본값은 `~/.local/state/silverplate/`,
Windows에서는 `%USERPROFILE%\.local\state\silverplate\`)에 한 줄이 추가됩니다. 이 줄에는 문서의
경로(또는 지정한 이름), 본문을 식별하는 값(해시), 사용한 독자와 팩, 그리고 목록에서 걸린 용어와
그 횟수가 들어갑니다. 나중에 어떤 지적을 받아들이고 어떤 지적을 넘겼는지 이 기록으로 볼 수
있습니다. 초안의 본문은 기록하지 않습니다. 목록의 용어 외에 기록에 남을 수 있는 단어는 직접 추가한
개인 항목의 용어, 대신 쓸 말, 예문뿐입니다.

## 현황

버전 `0.2.0`. 프로그램은 다섯 가지 시스템용으로 빌드하고 테스트했습니다. Apple 칩과 Intel의 macOS,
x86_64와 arm64의 Linux, x86_64의 Windows입니다([프로그램 다운로드](#프로그램-다운로드-macos-linux-windows)
참조). Claude Desktop 확장 프로그램(`silverplate.mcpb`)은 Apple 칩 Mac 전용입니다. Intel Mac, Linux,
Windows에서는 프로그램을 AI 앱에 직접 연결합니다([AI 앱 연결](#5-ai-앱-연결) 참조). macOS와 Linux에서는
새 버전을 설치하면 AI 앱이 자동으로 새 버전을 사용합니다. Windows에서는 업데이트한 뒤 AI 앱을 다시
시작하십시오.

## Claude Desktop에 설치 (macOS, Apple 칩)

1. [Releases](https://github.com/ie-on-ai/silverplate/releases) 페이지에서 `silverplate.mcpb`를
   다운로드합니다. 릴리스마다 `SHA256SUMS`도 함께 올라오므로, 설치 전에 파일을 확인할 수 있습니다
   ([프로그램 다운로드](#프로그램-다운로드-macos-linux-windows) 참조).
2. `silverplate.mcpb`를 두 번 클릭하고 Claude Desktop에서 **Install**을 누릅니다. Claude Desktop은
   이 확장 프로그램이 컴퓨터에 접근하며 개발자가 Anthropic의 확인을 받지 않았다고 경고합니다. 파일로
   설치하는 모든 확장 프로그램에 나오는 경고입니다.
3. 새 대화에서 Claude에게 silverplate로 초안을 점검해 달라고 하거나, 지정한 대상(예: 발표, 한 팀에
   보내는 보고서)을 위한 나만의 팩을 만들어 달라고 요청합니다.

나만의 팩과 개인 항목은 내 컴퓨터의 `~/.config/silverplate/personal/`에 있으며, 확장 프로그램에 들어
있는 무료 목록과 따로 보관됩니다.

- **업데이트:** 파일로 설치한 확장 프로그램은 스스로 업데이트하지 않으며, Claude Desktop은 새 파일을
  기존 확장 프로그램 위에 설치하지 않습니다. Releases에서 새 `silverplate.mcpb`를 다운로드하고, Claude
  Desktop 설정에서 확장 프로그램을 제거한 뒤 새 파일을 설치하십시오. 들어 있는 무료 목록은 바뀌고,
  나만의 팩은 그대로 남습니다.
- **전에 silverplate를 직접 설정한 경우:** 먼저 `claude_desktop_config.json`에서 `silverplate` 항목을
  지우십시오. 이름이 같으면 Claude Desktop은 직접 설정한 쪽을 실행하고, 확장 프로그램은 시작되지
  않습니다.
- **제거:** Claude Desktop에서 확장 프로그램을 제거해도 `~/.config/silverplate/personal/`은 남으므로,
  나만의 팩은 보존됩니다.

## 무료 목록

`lists/` 폴더에는 무료 목록 네 개가 있습니다. 모두 기본으로 불러오며, Claude Desktop 확장 프로그램에도
들어 있습니다. 대부분의 글쓴이에게 맞는 일반 목록이고, 나나 내 분야에만 해당하는 단어는 나만의 팩에
넣습니다(위 "Claude Desktop에 설치" 참조).

- `ai-habits` — 한국어 가독성: 내용 없는 틀, 상투적인 서두와 맺음말, 이중 피동, 번역한 듯 딱딱한 조사.
- `ai-habits-en` — 영어 가독성: 내용 없는 틀, 상투적인 서두와 맺음말, 부풀린 표현, 대화의 흔적.
- `plain-en` — 장황한 영어 단어와 구절을 쉬운 영어로 바꾸는 목록.
- `markup` — 참고문헌 항목(`[n] ...`)을 점검하지 않아, 인용이 원래 언어 그대로 남도록 합니다.

`lists/voice/`에는 `silverplate voice scan`과 MCP `scan_voice` 도구에서 쓰는 기본 유의어 묶음(`ko.csv`,
`en.csv`)도 들어 있습니다. 과거에 쓴 글을 내 컴퓨터에서 읽어 흔한 대체어 대신 내가 자주 쓰는 단어를
찾고, 승인한 항목만 활용형 정규식과 함께 나만의 팩이나 전체 글에 추가할 수 있습니다.

각 항목의 출처는 목록 안에 적혀 있으며, [CONTENT-LICENSE.md](CONTENT-LICENSE.md)에도 모아 두었습니다.
AI 글쓰기 습관은 여러 목록 가운데 하나이며, 사람이 읽기에 더 분명한 글을 목표로 합니다. 결과가
깨끗하다는 것은 목록의 용어가 없다는 뜻일 뿐입니다. 무료 목록에 항목이나 수정을 제안하려면
[CONTRIBUTING.md](CONTRIBUTING.md)를 참조하십시오.

## 팩 공유

나만의 팩은 `~/.config/silverplate/personal/packs/` 안에 팩 이름으로 된 폴더 하나입니다.
`pack.toml`에 이름이 있고, `terms.csv`에 행이 들어 있습니다. 행을 추가하면, 예를 들어 어떤 단어가
한 대상에게는 괜찮다고 Claude에게 말하면, silverplate가 두 파일을 씁니다.

- **팩을 공유하려면** 그 폴더를 공개합니다. 예를 들어 내 GitHub 저장소에 올립니다.
- **공유된 팩을 쓰려면** 그 폴더를 `~/.config/silverplate/personal/packs/`에 복사합니다. 그 대상에게
  쓸 때 이름을 지정합니다. Claude에서는 "talk 팩으로 점검해 줘", 터미널에서는
  `silverplate check --pack talk draft.md`입니다.
- **모두에게 항목을 제안하려면** 풀 리퀘스트로 무료 목록에 제안합니다([CONTRIBUTING.md](CONTRIBUTING.md)
  참조). 공유된 팩에서 사람들이 고른 항목은 제자리에 맞는 말, 곧 '금 사과'가 되어 무료 목록에 들어갑니다.

공유한 팩은 공개됩니다. 팩에는 내 일에서 나온 이름과 단어가 들어 있는 경우가 많으므로, 공개하기 전에
항목을 읽어 보십시오.

## 프로그램 다운로드 (macOS, Linux, Windows)

[Releases 페이지](https://github.com/ie-on-ai/silverplate/releases)의 릴리스마다 다섯 가지 시스템용으로
빌드한 `silverplate` 프로그램이 있으며, Rust나 C 컴파일러 없이 바로 실행됩니다.

| 시스템 | 압축 파일 |
|---|---|
| macOS 11 이상, Apple 칩 | `silverplate-v0.2.0-aarch64-apple-darwin.tar.gz` |
| macOS 11 이상, Intel | `silverplate-v0.2.0-x86_64-apple-darwin.tar.gz` |
| Linux, x86_64 | `silverplate-v0.2.0-x86_64-unknown-linux-musl.tar.gz` |
| Linux, arm64 | `silverplate-v0.2.0-aarch64-unknown-linux-musl.tar.gz` |
| Windows, x86_64 | `silverplate-v0.2.0-x86_64-pc-windows-msvc.zip` |

Linux 프로그램은 필요한 라이브러리를 모두 포함하고 있어 어느 배포판에서나 바로 실행되고, Windows 프로그램은 C 런타임을 포함하므로
Visual C++ 재배포 패키지가 필요 없습니다. 각 압축 파일에는 프로그램, 이 README와 영어판, 라이선스,
`docs/reference.md`, `lists/`의 무료 목록 네 개, `THIRD-PARTY-LICENSES.md`(프로그램에 들어간 라이브러리의
고지와, Linux 압축 파일에서는 함께 링크한 C 라이브러리 musl의 고지)가 들어 있습니다.
[릴리스 워크플로](.github/workflows/release.yml)는 각 파일을 해당 시스템의 GitHub 호스팅 머신에서, 그
머신에서 테스트를 통과한 뒤에 빌드하고, 릴리스 전에 압축 파일에서 꺼내 실행해 봅니다. `SHA256SUMS`에는
각 파일의 SHA-256이 있습니다.

macOS와 Linux에서는 압축 파일과 `SHA256SUMS`를 한 폴더에 두고 다음을 실행합니다.

```sh
shasum -a 256 -c SHA256SUMS --ignore-missing   # macOS; Linux에서는 sha256sum -c SHA256SUMS --ignore-missing
tar -xzf silverplate-v0.2.0-aarch64-apple-darwin.tar.gz
cd silverplate-v0.2.0-aarch64-apple-darwin
./silverplate --version
./silverplate check --lists-dir lists README.ko.md
```

Windows에서는 PowerShell에서 다음을 실행합니다.

```powershell
Get-FileHash -Algorithm SHA256 silverplate-v0.2.0-x86_64-pc-windows-msvc.zip   # SHA256SUMS의 해당 줄과 비교
Expand-Archive silverplate-v0.2.0-x86_64-pc-windows-msvc.zip -DestinationPath .
cd silverplate-v0.2.0-x86_64-pc-windows-msvc
.\silverplate.exe --version
.\silverplate.exe check --lists-dir lists README.ko.md
```

프로그램에는 서명이 없습니다. macOS가 악성 소프트웨어 여부를 확인할 수 없다며 `silverplate`를 열지
않으면, 다운로드할 때 붙은 표시를 지우십시오: `xattr -d com.apple.quarantine silverplate`. Windows
SmartScreen이 프로그램을 막으면 "추가 정보"를 누른 뒤 "실행"을 선택하십시오.

프로그램을 `PATH`에 있는 폴더에 두면 `silverplate`로 실행할 수 있습니다. 그다음 아래 2단계로 넘어가십시오.
설정 폴더에 복사하거나 `--lists-dir`로 지정할 폴더는 압축 파일 안의 `lists` 폴더입니다.

## 소스에서 시작하기 (CLI, LSP, AI 앱)

### 1. 설치

빌드하지 않으려면 위에서 프로그램을 다운로드하십시오.

Rust가 없다면 <https://rustup.rs>에서 설치하고, `cargo`가 `PATH`에 잡히도록 새 터미널을 여십시오.
silverplate는 최신 안정판 Rust로 빌드합니다. 전에 rustup으로 Rust를 설치했다면 먼저 `rustup update`를
실행하십시오. Linux에서는 C 링커도 필요합니다. `cc`가 없다면 `build-essential`(Debian, Ubuntu) 또는
`gcc`(Fedora)를 설치하십시오. 그다음:

```sh
git clone https://github.com/ie-on-ai/silverplate
cd silverplate
cargo install --path . --locked
```

이렇게 하면 `silverplate`가 `~/.cargo/bin`에 설치됩니다.

업데이트하려면 같은 `cargo install`을 다시 실행합니다. macOS와 Linux에서는 이미 silverplate를 실행 중인
AI 앱이 다음 점검 전에 자동으로 새 버전을 사용합니다. Windows에서는 AI 앱을 다시 시작하십시오.
편집기에는 그 편집기에서 silverplate를 다시 시작하라는 메시지가 나옵니다.

### 2. 단어 목록 추가

`silverplate` 프로그램에는 내장된 목록이 없습니다. 설정 폴더(또는 `--lists-dir`)에서 단어 목록을
읽습니다. 작은 예제 설정(영어용과 한국어용 작은 팩 하나씩)으로 시작하려면 `examples/config/`를
복사합니다.

```sh
dir="${XDG_CONFIG_HOME:-$HOME/.config}/silverplate"
[ -e "$dir/config.toml" ] || { mkdir -p "$dir" && cp -R examples/config/. "$dir/"; }
```

Windows의 설정 폴더는 `%USERPROFILE%\.config\silverplate`입니다(`XDG_CONFIG_HOME` 변수가 있으면
`%XDG_CONFIG_HOME%\silverplate`). PowerShell에서는 다음과 같습니다.

```powershell
$dir = "$env:USERPROFILE\.config\silverplate"
if (-not (Test-Path "$dir\config.toml")) { New-Item -ItemType Directory -Force $dir | Out-Null; Copy-Item -Recurse examples\config\* $dir }
```

무료 목록 네 개를 쓰려면 `lists/`를 그 폴더에 복사하거나, `silverplate check`, `silverplate lsp`,
`silverplate mcp`에 `--lists-dir /path/to/silverplate/lists`를 지정합니다. 설정 폴더에 이미
`config.toml`이 있으면 위 명령은 기존 설정을 건드리지 않습니다.

### 3. 첫 점검

복제한 `silverplate` 폴더 안에서, 예제 설정을 둔 상태로 두 예제 초안을 점검합니다.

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

각 줄은 `파일:줄: 종류: 용어 → 대신 쓸 말`입니다. 명령은 지적 사항이 있으면 `1`, 초안이 깨끗하면 `0`,
파일이 없을 때처럼 실행할 수 없으면 `2`를 반환하고 끝납니다.

영어 초안의 "Network bandwidth"와 한국어 초안의 "스펙트럼"은 보고되지 않습니다. 예제 팩이 이 둘을
그대로 써도 되는 단어(keep 행)로 표시하므로, "bandwidth"와 "스펙" 행이 이 둘에는 적용되지 않습니다.

### 4. 지적 읽기

- `replace`: 다른 말로 바꾸도록 제안합니다. 제안된 말을 넣고 문장을 다시 읽어 보십시오.
- `unexplained`: 독자가 모를 수 있는 용어를 뜻 없이 썼습니다. 처음 쓸 때 쉬운 말 뒤에 용어를 붙여 쓰십시오:
  평균 고장 간격(MTBF).
- `markup`: 서식이 의도대로 적용되지 않습니다. Markdown에서는 닫는 `**` 앞에 문장부호가 있고 바로 뒤에
  글자가 이어지면 굵게 표시가 닫히지 않습니다. `**"예방 정비"**입니다`가 그 예이며, 독자에게 별표가 그대로
  보입니다. 따옴표를 밖으로 옮기십시오: `"**예방 정비**"입니다`.
- `markdown-leak`: Org나 HTML 파일에 남은 Markdown 굵게 표시(`**`)로, 별표가 그대로 보입니다.

지적에 동의하지 않으면 6단계를 보십시오.

### 5. AI 앱 연결

MCP 서버는 작성 지침, 점검, 나만의 팩, 개인 행과 기록을 AI 앱에 도구로 제공합니다.

Claude Code:

```sh
claude mcp add --scope user silverplate -- "$(command -v silverplate)" mcp
```

Windows에서는 프로그램의 전체 경로를 대신 씁니다. 예:
`claude mcp add --scope user silverplate -- C:\Tools\silverplate.exe mcp`.

`.mcpb` 확장 프로그램 없이 쓰는 Claude Desktop(macOS)은 셸의 `PATH`를 읽지 않고 `~` 기호도
인식하지 못하므로 전체 경로를 적어야 합니다. `command -v silverplate`를 실행하고, 출력된 경로를
`~/Library/Application Support/Claude/claude_desktop_config.json`의 `silverplate` 항목에 넣은 뒤
Claude Desktop을 다시 시작하십시오.

```json
{
  "mcpServers": {
    "silverplate": { "command": "/absolute/path/to/silverplate", "args": ["mcp"] }
  }
}
```

파일에 이미 `mcpServers` 부분이 있으면 그 안에 `silverplate` 항목을 추가하십시오. Windows에서는 파일이
`%APPDATA%\Claude\claude_desktop_config.json`이고, 그 안의 경로는 `"C:\\Tools\\silverplate.exe"`처럼
역슬래시를 두 번씩 씁니다. Linux에서는 Claude Code나 다른 MCP 앱을 쓰십시오. 표준 입력과 출력으로 MCP
서버를 시작하는 앱이면 `silverplate mcp`를 실행할 수 있습니다.

그다음 이렇게 요청해 보십시오.

- "이 메모로 팀장님께 드릴 주간 보고를 silverplate 작성 지침에 맞춰 써 줘."
- "draft.md를 silverplate로 점검하고 지적된 곳을 고쳐 줘."

AI 앱 없이도 `silverplate guide --language ko`로 같은 지침을 볼 수 있습니다.

### 6. 내 단어 추가

예제 목록은 설정 폴더의 `packs/example-en/terms.csv`와 `packs/example-ko/terms.csv`에 있습니다. 각 행은
`term,regex,gloss,action,source`입니다. 단어, 선택 사항인 패턴, 대신 쓸 말(또는 용어의 뜻), 그리고
`replace`, `explain`, `keep` 가운데 하나입니다. 독자가 어려워하는 단어를 추가하면 다음 점검부터
쓰입니다.

목록이 지적하는 단어를 목록을 고치지 않고 그대로 두려면 개인 항목을 추가합니다.

```sh
silverplate personal add MTBF --keep --all
```

## 내 보고서

silverplate는 내 기록으로 기간별 보고서를 만들 수 있습니다. 초안을 처음 쓴 모델마다, 목록이 1,000자당
몇 단어를 잡았는지, 그리고 마지막 점검까지 그중 몇 개가 사라졌는지를 보여 줍니다.

```sh
silverplate check --model claude-opus-5-5 draft.md
silverplate report --since 2026-12-16 --until 2026-12-31
```

Claude Desktop 확장 프로그램에서 점검했다면, 보고서에 그 무료 목록의 이름이 나오도록 확장 프로그램의
`lists` 폴더를 `--lists-dir`로 지정하십시오.

보고서는 `silverplate-report-<since>-<until>.md`와 `.json` 두 파일입니다. 원하면 공개 저장소에 올릴 수
있습니다. 아무것도 업로드되지 않습니다.

- 모델 이름은 AI가 스스로 밝힌 것입니다. silverplate는 이를 확인하지 않습니다.
- 보고서에는 초안의 본문, 문서 이름이나 경로, 본문 해시, 개인 항목의 단어, 목록 식별값, 공개로 표시하지 않은
  팩의 이름이 들어가지 않습니다.
- 모델마다 쓴 초안이 서로 다르므로, 각 숫자는 초안 수와 함께 읽으십시오.
- silverplate는 내 단어를 내 목록과 대조합니다. AI 탐지기를 통과하는 방법이 아니며, 보고서도 그렇게
  말하지 않습니다.

레퍼런스의 [보고서](docs/reference.md#silverplate-report---since-yyyy-mm-dd---until-yyyy-mm-dd---out-dir)를
참조하십시오.

## 더 알아보기

레퍼런스는 영어로 되어 있습니다.

- [독자](docs/reference.md#readers): 임원이나 팀장처럼 한 독자를 위한 단어 목록.
- [설정](docs/reference.md#configuration): 팩, 이름으로 고르는 팩, 폴더별 설정.
- [개인 항목](docs/reference.md#personal-rows): 내가 고친 내용으로, 다음 점검부터 바로 쓰입니다.
- [기록](docs/reference.md#the-record): 각 지적이 어떻게 되었는지(`silverplate record`).
- [`silverplate lsp`](docs/reference.md#silverplate-lsp): 편집기(Emacs, Neovim)에서 보는 지적.
- [전체 레퍼런스](docs/reference.md).

## 기여

[CONTRIBUTING.md](CONTRIBUTING.md)를 참조하십시오.

## 라이선스

코드는 MIT 라이선스입니다. [LICENSE](LICENSE)를 참조하십시오. 단어 목록(`lists/`, `examples/`)과
문서(`*.md`)는 CC BY 4.0입니다. [CONTENT-LICENSE.md](CONTENT-LICENSE.md)를 참조하십시오.
