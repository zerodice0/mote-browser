# mote

mote는 AI 에이전트가 셸 명령으로 웹을 조작할 때 쓰는 헤드리스 브라우저입니다. HTML, DOM, JavaScript, 네트워크, 쿠키, 폼을 실행하지만 화면은 그리지 않습니다. 픽셀 대신 페이지의 제목, 접근성 컨트롤, 상태, 행동 뒤에 바뀐 줄만 짧은 텍스트로 출력합니다. Linux와 macOS에서 동작합니다.

문서를 읽거나, 폼을 채우거나, 웹 앱에서 정해진 작업을 반복할 때처럼 화면을 볼 필요가 없고 메모리와 토큰을 아껴야 하는 작업에 맞습니다. 다음과 같은 경우에는 mote 대신 Chrome 같은 브라우저를 써야 합니다.

- 화면을 확인해야 하는 작업에는 맞지 않습니다. mote는 화면을 그리지 않으므로 스크린샷, 실제 레이아웃 좌표, WebGL, WebAssembly, 이미지·폰트·미디어 재생을 지원하지 않습니다.
- 봇 차단을 통과해야 하는 사이트에는 맞지 않습니다. mote는 자동화 탐지를 우회하지 않으며, User-Agent에 `mote`를 적고 `navigator.webdriver` 값을 `true`로 둡니다. CAPTCHA나 봇 차단이 있는 사이트는 열리지 않을 수 있습니다.
- 사용자가 이미 로그인해 둔 브라우저 탭이 필요한 작업에는 맞지 않습니다. 작업 도중에 Chrome이 필요해지면 `mote handoff`로 작업을 넘길 수 있습니다.
- 탭마다 프로세스를 나누는 강한 격리가 필요하면 맞지 않습니다. 자세한 내용은 [보안 모델](#보안-모델) 절을 먼저 읽어야 합니다.

## 빠른 시작

저장소에 들어 있는 시험용 페이지로 동작을 확인할 수 있습니다. 먼저 다른 셸에서 로컬 HTTP 서버를 실행합니다. 데몬은 첫 `mote` 명령을 실행할 때 자동으로 시작합니다.

```sh
python3 -m http.server 8000 --bind 127.0.0.1 -d tests/fixtures
```

```console
$ mote open http://127.0.0.1:8000/bench-todo.html
http://127.0.0.1:8000/bench-todo.html "Todo benchmark"
# Todo benchmark
form:
  e1 textbox New todo required
  e2 button Add todo
status: No todos
$ mote fill e1 'Buy milk'
~ e1 textbox New todo =Buy milk required
$ mote click 'button:Add todo'
~ e1 textbox New todo required
+ e3 checkbox Buy milk [ ]
+ e4 button Delete todo
~ status: Todo active
$ mote check 'checkbox:Buy milk'
~ e3 checkbox Buy milk [x]
~ status: Todo complete
```

`open`은 페이지 스냅숏을 출력합니다. 첫 줄에는 URL과 제목이 나오고, `#`은 제목 단계를, `e1`은 요소 참조를, `=값`·`[x]`·`(disabled)`는 요소 상태를 나타냅니다. 행동 명령은 추가된 줄(`+`), 바뀐 줄(`~`), 없어진 줄(`-`)만 출력합니다. 페이지가 이동했거나 내용이 많이 바뀌면 새 스냅숏을 출력하고, 바뀐 내용이 없으면 `no change`를 출력합니다.

## 설치

Rust 1.95 이상과 C 컴파일러가 필요하며, Linux와 macOS에서 동작합니다. 저장소 이름은 `mote-browser`이고 설치되는 명령 이름은 `mote`입니다.

```sh
cargo install --git https://github.com/zerodice0/mote-browser
```

소스를 직접 받아서 설치하려면 다음 명령을 실행합니다.

```sh
git clone https://github.com/zerodice0/mote-browser.git
cd mote-browser
cargo install --path .
```

## 에이전트에 붙이기

에이전트가 mote의 출력 형식과 작업 순서를 익히도록 하려면 `mote guide`의 출력을 읽게 합니다. 개별 명령의 정확한 옵션과 문법은 `mote help <명령>`으로 확인할 수 있습니다.

[skills/mote/SKILL.md](skills/mote/SKILL.md)는 에이전트가 언제 mote를 선택해야 하는지, 여러 에이전트가 데몬 하나를 함께 쓸 때 세션을 어떻게 나누어야 하는지를 정리한 스킬 문서입니다. Node.js가 설치되어 있으면 아래 명령으로 Claude Code와 pi에서 사용할 수 있도록 사용자 전역에 설치합니다.

```sh
npx skills add https://github.com/zerodice0/mote-browser --skill mote --global --agent claude-code pi --yes
```

스킬 원본은 `~/.agents/skills/mote`에 설치되므로 이 디렉터리를 읽는 omp에서도 사용할 수 있습니다. 이 명령은 스킬 문서만 설치하며 `mote` 실행 파일은 함께 설치하지 않습니다.

같은 사용자 계정의 여러 에이전트가 데몬 하나를 공유하므로, 에이전트마다 `-s <작업명>`으로 세션을 분리해서 쓰는 것을 권장합니다. 작업이 끝난 뒤에는 다른 에이전트의 탭까지 닫히는 `mote stop`을 쓰지 않고, 자기 세션의 탭만 `mote -s <작업명> close`로 닫습니다.

## 다른 브라우저와의 비교

2026-12-26에 AMD Ryzen Z1 Extreme(Linux 7.3.9)에서 조합마다 3회 측정한 중앙값입니다. mote 0.1.0, Google Chrome 157.0.8103.78, Lightpanda 1.0.11, Obscura 0.2.9를 비교했습니다. Chrome은 백그라운드 업데이트를 끄고 같은 프로필을 예열한 뒤 GPU 래스터화로 실행했습니다. 메모리는 페이지를 연 직후의 전체 PSS(MiB)이고, 탐색 CPU는 그때까지의 누적 CPU 시간(초)입니다. 전체 측정 조건과 원본 표는 [bench/results-2026-12-26.md](bench/results-2026-12-26.md)에 있습니다.

### 페이지별 메모리, CPU, 열기 시간

아래 표는 본문 검증을 3회 모두 통과한 여섯 페이지의 결과입니다. `www.naver.com`은 mote(0/3), Lightpanda(0/3), Obscura(1/3) 모두 본문 글이나 요소 수가 Chrome과 달라 비교에서 제외했습니다.

| 페이지 | mote (PSS / CPU / 열기) | Chrome (PSS / CPU / 열기) | Lightpanda (PSS / CPU / 열기) | Obscura (PSS / CPU / 열기) |
| --- | --- | --- | --- | --- |
| Hacker News | 12.16 MiB / 0.03초 / 919 ms | 508.13 MiB / 0.52초 / 855 ms | 28.27 MiB / 0.01초 / 613 ms | 55.18 MiB / 0.04초 / 757 ms |
| docs.rs/ureq | 15.57 MiB / 0.06초 / 182 ms | 516.51 MiB / 0.64초 / 340 ms | 28.91 MiB / 0.01초 / 86 ms | 64.71 MiB / 0.12초 / 173 ms |
| vuejs.org | 21.01 MiB / 0.19초 / 771 ms | 444.48 MiB / 0.84초 / 685 ms | 40.63 MiB / 0.08초 / 232 ms | 64.87 MiB / 0.27초 / 464 ms |
| react.dev | 34.97 MiB / 0.52초 / 643 ms | 457.29 MiB / 1.37초 / 621 ms | 64.64 MiB / 0.32초 / 381 ms | 87.75 MiB / 0.66초 / 791 ms |
| MDN HTML | 19.68 MiB / 0.16초 / 1534 ms | 437.67 MiB / 0.77초 / 283 ms | 49.33 MiB / 0.11초 / 159 ms | 69.11 MiB / 0.25초 / 408 ms |
| github.com/rust-lang/rust | 69.74 MiB / 1.39초 / 2035 ms | 520.59 MiB / 1.36초 / 563 ms | 68.94 MiB / 0.29초 / 322 ms | 93.42 MiB / 0.39초 / 455 ms |

다중 탭(10개 탭) 측정에서 본문 검증을 모두 통과한(30/30) mote와 Chrome을 비교하면, mote는 전체 PSS 196.46 MiB(탭당 20.48 MiB)를 썼고 Chrome은 906.34 MiB(탭당 51.91 MiB)를 써서 Chrome 대비 메모리 사용량이 4.61× 적었습니다. Lightpanda(28/30)와 Obscura(27/30)는 일부 탭의 본문이 Chrome과 달라 다중 탭 비교에서 제외했습니다.

측정 결과에서 mote가 앞서는 점과 뒤지는 점은 다음과 같습니다.

- 메모리(PSS)는 본문이 확인된 여섯 페이지에서 Chrome보다 7.47×~41.80× 적었고, Obscura보다도 모두 적었습니다. Lightpanda와 비교하면 다섯 페이지에서는 mote가 적었고 `github.com/rust-lang/rust`에서는 69.74 MiB와 68.94 MiB로 거의 같았습니다. 다만 익명 전용 메모리는 `github.com/rust-lang/rust`에서 Lightpanda(32.39 MiB)가 mote(60.68 MiB)보다 적었습니다.
- 무거운 페이지의 CPU 사용량은 mote가 불리합니다. JIT 컴파일러가 없는 QuickJS 기반이므로 스크립트가 많을수록 Chrome과의 차이가 줄어듭니다. `github.com/rust-lang/rust`에서는 mote가 1.39초로 Chrome(1.36초, Chrome ÷ mote 0.98×)이나 Obscura(0.39초)보다 CPU를 더 썼습니다.
- Lightpanda는 본문이 확인된 여섯 페이지 모두에서 mote보다 CPU를 적게 썼습니다(0.01초~0.32초 대 0.03초~1.39초).
- 정착까지 걸리는 시간(열기 시간)은 mote가 긴 편입니다. `mote open`은 페이지가 정착할 때까지 기다리므로, `load` 기준인 Chrome이나 다른 엔진보다 늦게 끝나는 경우가 많습니다. 예를 들어 `github.com/rust-lang/rust`는 mote가 2035 ms, Chrome이 563 ms, Lightpanda가 322 ms, Obscura가 455 ms였고, MDN HTML은 mote가 1534 ms, Chrome이 283 ms, Lightpanda가 159 ms, Obscura가 408 ms였습니다.

### 조작 왕복 시간과 출력량

할 일 추가·완료·삭제 작업의 동작당 왕복 시간(100회 중앙값)과 전체 출력량(토큰 추정 `cl100k_base`)입니다. mote와 agent-browser 0.45.1의 시간에는 CLI 실행 비용이 포함되며, Playwright 1.66.1은 이미 CDP로 연결된 SDK에서 측정한 값입니다.

| 도구 | 클릭 | 입력 | Todo 전체 출력 | 도구 ÷ mote (클릭 / 입력 / 토큰) |
| --- | --- | --- | --- | --- |
| mote | 2.36 ms | 2.14 ms | 409자 / 121토큰 | 1.00× / 1.00× / 1.00× |
| Playwright | 29.96 ms | 3.36 ms | 931자 / 278토큰 | 12.68× / 1.57× / 2.30× |
| agent-browser | 265.24 ms | 266.46 ms | 824자 / 291토큰 | 112.29× / 124.31× / 2.40× |

<details>
<summary>초기 스냅숏 출력량 비교 펼치기</summary>

본문이 확인된 여섯 페이지에서 첫 스냅숏의 토큰 수는 Playwright보다 2.02×~7.34× 작았습니다. mote는 스냅숏을 6,000자에서 자르므로 `docs.rs/ureq`, MDN HTML, `github.com/rust-lang/rust`의 차이에는 잘린 분량이 포함됩니다. agent-browser와는 0.71×~4.15×였으며, `react.dev`에서는 agent-browser(1015토큰)가 mote(1436토큰)보다 작았습니다.

| 페이지 | mote (글자 / 토큰) | Playwright (글자 / 토큰) | agent-browser (글자 / 토큰) | 토큰 배수 (Playwright / agent-browser) |
| --- | --- | --- | --- | --- |
| Hacker News | 4922 / 1621 | 36174 / 9095 | 16550 / 5791 | 5.61× / 3.57× |
| docs.rs/ureq | 5995 / 1500 | 42276 / 11009 | 8446 / 2844 | 7.34× / 1.90× |
| vuejs.org | 2829 / 762 | 5356 / 1542 | 2457 / 850 | 2.02× / 1.12× |
| react.dev | 5601 / 1436 | 19126 / 5563 | 3117 / 1015 | 3.87× / 0.71× |
| MDN HTML | 6012 / 1460 | 21701 / 5925 | 5313 / 1769 | 4.06× / 1.21× |
| github.com/rust-lang/rust | 6005 / 1762 | 35052 / 10450 | 22220 / 7308 | 5.93× / 4.15× |

</details>

## 사용법

### 자주 쓰는 명령

명령은 `mote [-s 세션] [-t 탭] [-q] <명령> [인자]` 형식으로 실행하며, `-s`, `-t`, `-q`는 명령 뒤에 적어도 됩니다. `-q`를 붙이면 행동 결과를 `ok`로 줄여 출력합니다. 자세한 문법은 `mote help <명령>`으로 확인합니다.

| 명령 | 하는 일 |
| --- | --- |
| `open <url> [-n [--popup=N]]`, `back`, `forward`, `reload` | 페이지를 열거나 이동합니다. `-n`은 새 탭에 열고, `-n --popup=N`은 보고된 팝업을 엽니다. |
| `snap [--all --urls --max N --from N --in 대상]` | 컨트롤, 제목, 상태를 봅니다. `--all`은 긴 본문을 줄이지 않고, `--urls`는 링크 주소를 붙입니다. |
| `read [--max N --from N --find 글 --in 대상 --links]` | 본문을 Markdown 형식으로 읽습니다. |
| `find <글>`, `get <대상> [text\|value\|html\|속성]`, `url`, `title` | 필요한 요소나 값만 찾고 읽습니다. |
| `click <대상> [--dismiss]`, `dblclick`, `hover`, `focus`, `check`, `uncheck`, `submit` `<대상>` | 대상을 조작합니다. `--dismiss`는 클릭이 끝날 때까지 확인·입력·페이지 이탈 대화 상자를 취소합니다. |
| `fill <대상> <글\|--stdin\|--from-file 경로>`, `type <대상> <글>` | 값을 바꾸거나 키를 하나씩 입력합니다. 옵션처럼 보이는 글 앞에는 `--`를 붙입니다. |
| `select <대상> <값...>`, `upload <대상> <파일...>`, `press <키> [대상]`, `scroll [대상]` | 옵션 선택, 파일 첨부, 키 입력, 스크롤을 처리합니다. `upload` 결과에는 경로 대신 파일명이 나옵니다. |
| `wait <조건> [--timeout 초]`, `expect <조건>` | 조건이 맞을 때까지 기다리거나, 기다리지 않고 바로 확인합니다. |
| `run <묶음\|@이름\|-> [이름=값 ...] [--save 이름]`, `plans [rm 이름]` | 여러 단계를 한 번에 실행하고 저장된 묶음을 관리합니다. |
| `eval <js\|-> [--timeout 초]` | JavaScript를 실행하고 결과를 출력합니다. `-`를 주면 stdin에서 읽습니다. |
| `tabs [use N\|close N]`, `close`, `sessions` | 탭과 세션을 관리합니다. |
| `cookies [list [도메인]\|import 파일\|clear [도메인]]`, `clear [사이트\|--all]` | 쿠키와 저장소를 관리합니다. |
| `log`, `requests [글]`, `save <url\|N> -o <파일>` | 콘솔과 요청 기록을 보고, 세션 쿠키로 파일을 내려받거나 N번째 기록된 다운로드를 저장합니다. |
| `status`, `stop`, `help [명령]`, `guide`, `version` | 데몬 상태를 보거나 종료하고, 도움말과 버전을 출력합니다. |

공통 규칙은 다음과 같습니다.

- 조건은 보이는 글, `url:부분`, `css:선택자`, `gone:대상` 형식을 지원합니다. `wait`에는 `idle`과 `1500ms` 같은 시간도 쓸 수 있습니다.
- 이동 명령(`open`, `back`, `forward`, `reload`)과 행동 명령에는 `--wait 글`과 `--timeout 초`를 붙일 수 있습니다. 예를 들어 `mote click 'link:Sign in' --wait Password`처럼 씁니다.
- `scroll <대상>`은 가상 화면에 대상이 들어오도록 스크롤하고, 대상을 생략하면 한 화면만큼 진행합니다. 스크롤 이벤트나 `IntersectionObserver`로 항목을 더 불러오는 페이지에서 쓸 수 있습니다.
- 기본 제한 시간은 이동 15초, 행동 5초, `wait` 10초, `eval` 5초, 내려받기 60초입니다.
- 긴 출력은 `snap`이 6,000자, `read`가 8,000자에서 잘리며 이어 볼 명령(`--from N`)을 함께 안내합니다.
- 종료 코드는 성공 0, 실패 1, 사용법 오류 2, 데몬 연결 실패 3이며, 오류 메시지는 stderr에 출력합니다.

### 대상 지정

| 형식 | 예 | 뜻 |
| --- | --- | --- |
| 참조 | `e7` | 스냅숏에 나온 번호입니다. 노드가 사라지면 쓸 수 없고 번호를 다시 쓰지 않습니다. |
| 역할:이름 | `button:Save`, `button:Save#2` | 접근성 역할과 이름입니다. `#2`는 두 번째 항목을 가리킵니다. |
| `text:` | `text:Welcome` | 보이는 글로 대상을 찾습니다. |
| `css:` | `css:form input` | CSS 선택자로 대상을 찾습니다. |
| 접두사 없음 | `Email` | 이름, 라벨, placeholder, 보이는 글로 대상을 찾습니다. |

같은 이름의 일반 글과 조작 가능한 요소가 함께 있으면 조작 가능한 요소를 우선합니다. 입력란을 감싼 라벨은 별도 후보가 아니라 해당 입력란의 이름으로 사용합니다. 우선순위가 같은 후보가 여러 개면 후보와 참조를 출력하고 실패합니다. 숨겨졌거나 비활성인 대상도 이유를 출력하고 실패합니다.

<details>
<summary>다른 출처 iframe 다루기 펼치기</summary>

다른 출처의 iframe은 기본 스냅숏에서 한 줄로만 나옵니다. 내용을 보려면 그 iframe의 참조를 `--in`에 넘깁니다. 그 안의 컨트롤을 참조로 조작하면 해당 프레임의 변경분을 출력합니다. 이름이나 `css:`로는 다른 출처 iframe 안의 대상을 찾지 않습니다.

```console
$ mote open 'http://127.0.0.1:8000/frames.html?origin=http://localhost:8000' -n
http://127.0.0.1:8000/frames.html?origin=http://localhost:8000 "Frame isolation"
# Frame isolation
e1 iframe Same-origin child:
  ## Frame document sentinel
  e2 button Frame action
e3 iframe Cross-origin child [origin http://localhost:8000]:
$ mote snap --in e3
http://127.0.0.1:8000/frames.html?origin=http://localhost:8000 "Frame isolation"
e3 iframe Cross-origin child [origin http://localhost:8000]:
  ## Saturday workshop schedule
  e4 button Next workshop
  status: Schedule ready
```

</details>

### 묶음 실행

실행할 단계를 이미 알고 있으면 `run`으로 묶어서 한 번에 실행합니다. 단계는 `;`나 줄바꿈으로 나눕니다. 성공하면 마지막 단계의 출력만 나오고, 실패하면 실패한 단계 번호와 이유, 그 시점의 스냅숏이 나옵니다.

```sh
mote open http://127.0.0.1:8000/bench-todo.html -q
mote run 'fill "textbox:New todo" $title; click "button:Add todo"; expect "Todo active"' title='Buy milk' --save add-todo
mote reload -q
mote run @add-todo title='Read a book'
mote plans
```

`--save`는 묶음 원문만 저장하며 변숫값은 저장하지 않습니다. 단계 앞에 `?`를 붙이면 그 단계가 실패해도 다음 단계를 계속 실행합니다. `#`으로 시작하는 줄은 주석으로 처리합니다. `mote run -`은 묶음을 stdin에서 읽습니다. 묶음 안에서는 `run`과 `open -n`을 쓸 수 없습니다.

### 세션과 쿠키

`-s 이름`마다 쿠키, `localStorage`, 탭을 따로 관리합니다. 이름을 적지 않으면 `default` 세션을 씁니다. 쿠키(세션 쿠키 포함)와 `localStorage`는 파일에 저장되므로 `mote stop` 뒤에도 남습니다. 열린 탭, `sessionStorage`, `IndexedDB`는 저장하지 않으며, `IndexedDB`는 페이지를 다시 불러와도 비워집니다.

```sh
mote -s work open http://127.0.0.1:8000/snapshot.html
mote -s work cookies import cookies.txt
mote -s work cookies
mote -s work clear example.test
mote -s work clear --all
```

`cookies import`는 Netscape 형식과 JSON 배열을 읽습니다. `cookies`는 도메인, 이름, 경로만 출력하고 쿠키 값은 출력하지 않습니다. `clear`는 쿠키와 저장소를 함께 지웁니다. 인자가 없으면 현재 탭의 사이트를 지우고, `--all`을 주면 선택한 세션 전체를 지웁니다.

### 비밀 값

명령 인자는 셸 기록과 프로세스 목록에 남으므로, 비밀번호 같은 비밀 값은 파일이나 stdin으로 넘깁니다.

```sh
mote open http://127.0.0.1:8000/login.html -q
mote fill textbox:Password --from-file password.txt
printf %s "$PASSWORD" | mote fill textbox:Password --stdin
mote run 'fill textbox:User $user; fill textbox:Password $pw' user=ada --var-file pw=password.txt
printf %s "$PASSWORD" | mote run 'fill textbox:Password $pw' --var-stdin pw
```

파일과 stdin의 내용은 끝 줄바꿈까지 그대로 입력됩니다. 따라서 줄바꿈이 붙는 `echo` 대신 `printf %s`를 사용합니다. 비밀번호 칸의 값은 `snap`, `get` 등의 출력에서 `•••`로 가려집니다. 이미 값이 있는 칸을 다른 값으로 채우면 바뀐 줄이 표시되지만 새 값도 가려집니다. 다만 `eval`로 직접 읽은 값은 가리지 않습니다.

### 환경 변수와 파일

| 이름 | 뜻 |
| --- | --- |
| `MOTE_HOME` | 상태 디렉터리입니다. 기본값은 Linux에서 `$XDG_DATA_HOME/mote`(없으면 `~/.local/share/mote`), macOS에서 `~/Library/Application Support/mote`입니다. |
| `MOTE_SOCKET` | 데몬 소켓 경로입니다. 기본값은 `$XDG_RUNTIME_DIR/mote/sock`이고, `XDG_RUNTIME_DIR`이 없으면 `<임시 디렉터리>/mote-<uid>/sock`입니다. |
| `MOTE_IDLE_SECS` | 명령이 없을 때 데몬이 종료하기까지의 시간입니다. 기본값은 1800초입니다. |
| `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` | 프록시 주소입니다. 루프백 주소에는 쓰지 않습니다. |
| `LANG` | `Accept-Language` 요청 헤더에 씁니다. |

환경 변수는 데몬을 띄울 때 읽습니다. 값을 바꾸려면 `mote stop`으로 데몬을 종료한 뒤에 다시 실행합니다. 상태 디렉터리에는 `sessions/<이름>/cookies.json`, `sessions/<이름>/storage.json`, `plans/<이름>`이 저장됩니다.

## 다른 브라우저로 이어받기

화면을 직접 봐야 하거나 사용자가 이미 로그인한 Chrome이 필요해졌을 때는 `mote handoff`로 작업을 [a11y-autopilot](https://github.com/zerodice0/a11y-autopilot)의 `browser_run`으로 넘깁니다.

```sh
mote handoff > plan.json
```

- `mote handoff`는 페이지를 연 뒤 수행한 조작을 `browser_run` 인자 JSON으로 stdout에 출력하고, 넘기지 못한 내용은 stderr에 적습니다. a11y-autopilot은 새 Chrome 탭에서 같은 단계를 다시 실행합니다. `browser_run`이 `url` 인자를 지원하는 버전이 필요합니다.
- 이름이나 `id`로 하나만 고를 수 없는 대상, 대화 상자를 띄운 클릭, iframe 안의 조작처럼 그대로 다시 할 수 없는 단계가 나오면 그 앞까지만 넘깁니다.
- 쿠키와 저장소는 넘기지 않으며, Chrome에 로그인된 상태를 그대로 씁니다.
- 비밀번호는 출력하지 않으며, 비밀번호 입력 직전까지만 넘깁니다.
- 페이지를 연 뒤 같은 사이트에 GET이 아닌 요청을 보냈으면, 요청이 두 번 전송되는 일을 막기 위해 단계 없이 주소만 넘깁니다.

## 한계

- 표시 여부는 일부 CSS 속성으로 판단하고, 좌표와 크기는 문서 순서로 만든 근삿값입니다. 좌표를 쓰는 드래그나 캔버스로 그린 편집기·지도·게임은 조작할 수 없습니다. 화면 위치로 항목을 채우는 목록은 일부만 나올 수 있습니다.
- WebAssembly, WebGL, WebRTC, Service Worker, SharedWorker가 꼭 필요한 앱은 동작하지 않습니다. 전용 Worker는 동작하지만 페이지와 같은 스레드에서 실행합니다.
- 신뢰할 인증 기관은 내장 목록만 씁니다. 사설 인증서를 쓰는 사이트는 열리지 않습니다.
- `confirm()`에는 기본으로 「확인」을 답하고 결과에 `dialog:` 줄을 출력합니다. 클릭으로 생기는 `confirm()`·`prompt()`·페이지 이탈 확인을 미리 거절하려면 `click <대상> --dismiss`를 사용합니다.
- 새 창은 자동으로 열지 않으며, 결과의 `popup:` 줄에 여는 명령이 나옵니다.
- 마지막 명령에서 2초가 지나면 탭이 유휴 정지 상태에 들어가 타이머가 멈춥니다. 명령이 없는 동안 배경에서 계속 돌아야 하는 페이지에는 맞지 않습니다.

## 보안 모델

- 상태 파일은 `0600`, 디렉터리는 `0700` 권한을 사용하며 소유자가 다르면 거절합니다. 소켓은 같은 사용자만 쓸 수 있습니다. 상태 파일은 암호화하지 않으므로 같은 계정의 다른 프로그램이 읽을 수 있습니다.
- 출처 격리(동일 출처 정책, CORS, SameSite, iframe `sandbox`)는 한 프로세스 안에서 코드로 검사합니다. Chrome과 같은 프로세스 샌드박스가 없으므로 JavaScript 엔진의 취약점이 악용되면 데몬의 권한이 모두 노출됩니다. 신뢰하지 않는 사이트를 열 때는 권한이 적은 계정이나 컨테이너에서 실행해야 합니다.
- CSP는 `frame-ancestors`만 적용합니다.
- 페이지의 글은 신뢰할 수 없는 입력입니다. mote는 제어 문자를 지우고 `e12`처럼 참조와 비슷한 글을 `\e12`로 표시하지만, 글에 담긴 지시를 걸러 내지는 않습니다.

## 개발과 시험

```sh
cargo build --release
cargo test --lib
cargo test --test e2e -- --test-threads 4
cargo test --test security -- --test-threads 4
cargo test --test limits -- --test-threads 4
```

시험은 로컬 서버와 `tests/fixtures`만 쓰므로 인터넷 연결이 필요하지 않습니다.

### 문서

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): 내부 구조와 설계 이유를 설명합니다.
- [bench/README.md](bench/README.md): 다른 브라우저와 비교해 성능을 측정하는 방법을 안내합니다.
- [bench/results-2026-12-26.md](bench/results-2026-12-26.md): 2026-12-26 벤치마크 전체 결과를 담고 있습니다.
- [skills/mote/SKILL.md](skills/mote/SKILL.md): 에이전트용 스킬 문서입니다.
- [vendor/rquickjs-sys/MOTE_PATCH.md](vendor/rquickjs-sys/MOTE_PATCH.md): QuickJS-ng에 적용한 패치 내용을 정리합니다.

## 라이선스

mote는 MIT 라이선스([LICENSE](LICENSE))를 따릅니다. `vendor/rquickjs-sys`와 `tests/fixtures/vendor`는 각자의 라이선스를 따릅니다.
