# mote

mote는 AI 에이전트가 셸 명령으로 웹을 조작할 때 쓰는 헤드리스 브라우저입니다. DOM과 JavaScript를 실행하고, 화면 대신 짧은 텍스트(제목, 컨트롤, 상태, 바뀐 줄)를 출력합니다. 문서를 읽거나, 폼을 채우거나, 웹 앱에서 정해진 작업을 반복할 때 씁니다. Linux와 macOS에서 동작합니다.

다음이 필요하면 mote 대신 Chrome 같은 브라우저를 쓰십시오.

- **화면.** mote는 화면을 그리지 않습니다. 스크린샷, 실제 레이아웃 좌표, WebGL, WebAssembly, 이미지·폰트·미디어 재생이 없습니다.
- **봇 차단을 통과해야 하는 사이트.** mote는 자동화 탐지를 우회하지 않습니다. User-Agent에 `mote`를 적고 `navigator.webdriver`는 `true`입니다. CAPTCHA나 봇 차단이 있는 사이트는 열리지 않을 수 있습니다.
- **강한 격리.** 탭마다 프로세스를 나누는 샌드박스가 없습니다. 「보안 모델」을 먼저 읽으십시오.

## 설치

Rust 1.95 이상과 C 컴파일러가 필요합니다. 저장소 이름은 `mote-browser`이고 명령은 `mote`입니다. 비공개 저장소이므로 아래 명령은 이 저장소를 읽을 수 있는 계정으로 GitHub 인증을 마친 기기에서만 동작합니다.

```sh
cargo install --git https://github.com/zerodice0/mote-browser
```

소스를 받아 설치하려면 다음과 같이 합니다.

```sh
git clone https://github.com/zerodice0/mote-browser.git
cd mote-browser
cargo install --path .
```

### 에이전트 스킬

[skills/mote/SKILL.md](skills/mote/SKILL.md)는 에이전트가 언제 mote를 고르고 어떻게 쓰는지 알려 주는 스킬입니다. 다음 명령은 Claude Code와 pi에서 쓰도록 사용자 전역에 설치합니다. Node.js가 필요합니다.

```sh
npx skills add https://github.com/zerodice0/mote-browser --skill mote --global --agent claude-code pi --yes
```

원본은 `~/.agents/skills/mote`에 놓이므로 이 폴더를 읽는 omp에서도 쓸 수 있습니다. mote 실행 파일은 함께 설치되지 않습니다.

## 빠른 시작

저장소에 있는 시험용 페이지로 따라 할 수 있습니다. 다른 셸에서 `python3 -m http.server 8000 --bind 127.0.0.1 -d tests/fixtures`를 실행해 둡니다. 데몬은 첫 명령이 자동으로 띄웁니다.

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

`open`은 스냅숏을 출력합니다. 첫 줄은 URL과 제목이고, `#`은 제목 단계, `e1`은 참조, `=값`·`[x]`·`(disabled)`는 상태입니다. 행동 명령은 추가된 줄(`+`), 바뀐 줄(`~`), 없어진 줄(`-`)만 출력합니다. 페이지를 옮겼거나 많이 바뀌면 새 스냅숏을 출력하고, 바뀐 것이 없으면 `no change`를 출력합니다. 에이전트에게는 `mote guide`의 출력을 읽게 하면 됩니다.

## 명령

`mote [-s 세션] [-t 탭] [-q] <명령> [인자]` 형식이며, 세 옵션은 명령 뒤에 적어도 됩니다. `-q`는 행동 결과를 `ok`로 줄입니다. 자세한 문법은 `mote help <명령>`으로 확인합니다.

| 명령 | 하는 일 |
| --- | --- |
| `open <url> [-n]`, `back`, `forward`, `reload` | 페이지를 열거나 이동합니다. `-n`은 새 탭에 엽니다. |
| `snap [--all --urls --max N --from N --in 대상]` | 컨트롤, 제목, 상태를 봅니다. `--all`은 긴 본문을 줄이지 않고, `--urls`는 링크 주소를 붙입니다. |
| `read [--find 글 --links --max N --from N --in 대상]` | 본문을 Markdown으로 읽습니다. |
| `find <글>`, `get <대상> [text\|value\|html\|속성]`, `url`, `title` | 필요한 것만 찾거나 읽습니다. |
| `click <대상> [--dismiss]`, `dblclick`, `hover`, `focus`, `check`, `uncheck`, `submit` `<대상>` | 대상을 조작합니다. `--dismiss`는 클릭 명령이 끝날 때까지 확인·입력·페이지 이탈 대화 상자를 취소합니다. |
| `fill <대상> <글>`, `type <대상> <글>` | 값을 바꾸거나 키를 하나씩 입력합니다. |
| `select <대상> <값...>`, `upload <대상> <파일...>`, `press <키> [대상]`, `scroll [대상]` | 옵션 선택, 파일 첨부, 키 입력, 스크롤을 처리합니다. `upload` 결과에는 경로 대신 파일명이 나옵니다. |
| `wait <조건> [--timeout 초]`, `expect <조건>` | 조건을 기다리거나, 기다리지 않고 바로 확인합니다. |
| `run <묶음\|@이름\|-> [이름=값 ...] [--save 이름]`, `plans [rm 이름]` | 여러 단계를 한 번에 실행하고 저장된 묶음을 관리합니다. |
| `eval <js\|-> [--timeout 초]` | JavaScript를 실행하고 결과를 출력합니다. |
| `tabs [use N\|close N]`, `close`, `sessions` | 탭과 세션을 관리합니다. |
| `cookies [list [도메인]\|import 파일\|clear [도메인]]`, `clear [사이트\|--all]` | 쿠키와 저장소를 관리합니다. |
| `log`, `requests [글]`, `save <url\|N> -o <파일>` | 콘솔과 요청 기록을 보고 파일을 내려받습니다. |
| `status`, `stop`, `help [명령]`, `guide` | 데몬 상태와 도움말입니다. |

- 조건은 보이는 글, `url:부분`, `css:선택자`, `gone:대상`입니다. `wait`에는 `idle`과 `1500ms` 같은 시간도 쓸 수 있습니다.
- 이동·행동 명령에는 `--wait 글`과 `--timeout 초`를 붙일 수 있습니다. 예: `mote click 'link:Sign in' --wait Password`
- `scroll <대상>`은 가상 화면에 대상이 들어오도록 스크롤하고, 대상을 생략하면 한 화면만큼 진행합니다. 스크롤이나 IntersectionObserver로 항목을 더 불러오는 페이지에서 쓸 수 있습니다.
- 기본 제한 시간은 이동 15초, 행동 5초, `wait` 10초, `eval` 5초, 내려받기 60초입니다.
- 긴 출력은 `snap` 6,000자, `read` 8,000자에서 자르고 이어 볼 명령(`--from N`)을 알려 줍니다.
- 종료 코드는 성공 0, 실패 1, 사용법 오류 2, 데몬 연결 실패 3입니다. 오류는 stderr에 씁니다.

## 대상 지정

| 형식 | 예 | 뜻 |
| --- | --- | --- |
| 참조 | `e7` | 스냅숏에 나온 번호입니다. 노드가 사라지면 쓸 수 없고 번호를 다시 쓰지 않습니다. |
| 역할:이름 | `button:Save`, `button:Save#2` | 접근성 역할과 이름입니다. `#2`는 두 번째 항목입니다. |
| `text:` | `text:Welcome` | 보이는 글로 찾습니다. |
| `css:` | `css:form input` | CSS 선택자로 찾습니다. |
| 접두사 없음 | `Email` | 이름, 라벨, placeholder, 보이는 글로 찾습니다. |

같은 이름의 일반 글과 조작 가능한 요소가 있으면 조작 가능한 요소가 우선입니다. 입력란을 감싼 라벨은 별도 후보가 아니라 해당 입력란의 이름으로 사용합니다. 우선순위가 같은 후보가 여러 개면 후보와 참조를 출력하고 실패합니다. 숨겨졌거나 비활성인 대상도 이유를 출력하고 실패합니다.

## 묶음 실행

단계를 알고 있으면 `run`으로 묶습니다. 단계는 `;`나 줄바꿈으로 나눕니다. 성공하면 마지막 단계의 출력만 나오고, 실패하면 단계 번호와 이유, 그 시점의 스냅숏이 나옵니다.

```sh
mote open http://127.0.0.1:8000/bench-todo.html -q
mote run 'fill "textbox:New todo" $title; click "button:Add todo"; expect "Todo active"' title='Buy milk' --save add-todo
mote reload -q
mote run @add-todo title='Read a book'
mote plans
```

`--save`는 묶음 원문만 저장하고 변숫값은 저장하지 않습니다. 단계 앞에 `?`를 붙이면 그 단계가 실패해도 계속합니다. `#`으로 시작하는 줄은 주석입니다. `mote run -`은 묶음을 stdin에서 읽습니다. 묶음 안에서 `run`과 `open -n`은 쓸 수 없습니다.

## 비밀 값

명령 인자는 셸 기록과 프로세스 목록에 남습니다. 비밀번호는 파일이나 stdin으로 넘깁니다.

```sh
mote open http://127.0.0.1:8000/login.html -q
mote fill textbox:Password --from-file password.txt
printf %s "$PASSWORD" | mote fill textbox:Password --stdin
mote run 'fill textbox:User $user; fill textbox:Password $pw' user=ada --var-file pw=password.txt
printf %s "$PASSWORD" | mote run 'fill textbox:Password $pw' --var-stdin pw
```

파일과 stdin의 내용은 끝 줄바꿈까지 그대로 들어갑니다. `echo`가 아니라 `printf %s`를 쓰십시오. 비밀번호 칸의 값은 `snap`, `get` 등에서 `•••`로 나옵니다. 이미 값이 있는 칸을 다른 값으로 채우면 바뀐 줄이 표시되지만, 새 값도 가려집니다. `eval`로 읽은 값은 가리지 않습니다.

## 세션, 쿠키, 데이터 지우기

`-s 이름`마다 쿠키, localStorage, 탭이 따로 있습니다. 이름을 적지 않으면 `default` 세션을 씁니다. 쿠키(세션 쿠키 포함)와 localStorage는 파일에 저장되어 `mote stop` 뒤에도 남습니다. 열린 탭, sessionStorage, IndexedDB는 저장하지 않습니다. IndexedDB는 페이지를 다시 불러와도 비워집니다.

```sh
mote -s work open http://127.0.0.1:8000/snapshot.html
mote -s work cookies import cookies.txt
mote -s work cookies
mote -s work clear example.test
mote -s work clear --all
```

`cookies import`는 Netscape 형식과 JSON 배열을 읽습니다. `cookies`는 도메인, 이름, 경로만 출력하고 값은 출력하지 않습니다. `clear`는 쿠키와 저장소를 함께 지웁니다. 인자가 없으면 현재 탭의 사이트, `--all`이면 선택한 세션 전체가 대상입니다.

## 다른 출처 iframe

다른 출처의 iframe은 기본 스냅숏에서 한 줄로만 나옵니다. 내용을 보려면 그 참조를 `--in`에 넣습니다. 그 안의 컨트롤을 참조로 조작하면 해당 프레임의 변경분을 출력합니다. 이름이나 `css:`로는 다른 출처 iframe 안의 대상을 찾지 않습니다.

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

## 환경 변수와 파일

| 이름 | 뜻 |
| --- | --- |
| `MOTE_HOME` | 상태 디렉터리입니다. 기본값은 Linux `$XDG_DATA_HOME/mote`(없으면 `~/.local/share/mote`), macOS `~/Library/Application Support/mote`입니다. |
| `MOTE_SOCKET` | 데몬 소켓 경로입니다. 기본값은 `$XDG_RUNTIME_DIR/mote/sock`이고, 이 변수가 없으면 `<임시 디렉터리>/mote-<uid>/sock`입니다. |
| `MOTE_IDLE_SECS` | 명령이 없을 때 데몬이 종료하기까지의 시간입니다. 기본값은 1800초입니다. |
| `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` | 프록시 주소입니다. 루프백 주소에는 쓰지 않습니다. |
| `LANG` | `Accept-Language` 요청 헤더에 씁니다. |

값은 데몬을 띄울 때 읽습니다. 바꾸려면 `mote stop` 뒤에 다시 실행합니다. 상태 디렉터리에는 `sessions/<이름>/cookies.json`, `sessions/<이름>/storage.json`, `plans/<이름>`이 있습니다.

## 성능

2026-12-26에 rogallyx(Ryzen Z1 Extreme, Linux 7.3.9)에서 조합마다 3회 측정한 중앙값입니다. Chrome 157은 백그라운드 다운로드를 끄고 프로필을 예열한 뒤 실제 GPU로 실행했습니다. 메모리는 페이지를 연 직후의 전체 PSS이고, CPU는 그때까지의 누적 시간입니다.

| 페이지 | mote 메모리 / CPU | Chrome 메모리 / CPU | Chrome ÷ mote |
| --- | --- | --- | --- |
| Hacker News | 12.2 MiB / 0.03초 | 508 MiB / 0.52초 | 41.8× / 17.3× |
| docs.rs/ureq | 15.6 MiB / 0.06초 | 517 MiB / 0.64초 | 33.2× / 10.7× |
| MDN HTML | 19.7 MiB / 0.16초 | 438 MiB / 0.77초 | 22.2× / 4.8× |
| vuejs.org | 21.0 MiB / 0.19초 | 444 MiB / 0.84초 | 21.2× / 4.4× |
| react.dev | 35.0 MiB / 0.52초 | 457 MiB / 1.37초 | 13.1× / 2.6× |
| github.com/rust-lang/rust | 69.7 MiB / 1.39초 | 521 MiB / 1.36초 | 7.5× / 1.0× |
| 탭 10개(위 페이지와 네이버를 순환) | 196 MiB | 906 MiB | 4.6× |

- 스크립트가 많은 페이지일수록 차이가 줄어듭니다. JIT가 없어 GitHub에서는 Chrome과 CPU를 비슷하게 씁니다.
- Lightpanda 1.0.11은 본문이 확인된 여섯 페이지 모두에서 mote보다 CPU를 적게 썼습니다. 메모리는 다섯 페이지에서 mote가 적었고, GitHub에서는 거의 같았습니다.
- 네이버는 본문의 글이나 요소 수가 Chrome과 달라 단독 비교에서 뺐습니다(mote 70.5 MiB, Chrome 470 MiB).
- `open`은 페이지가 정착할 때까지 기다리므로 Chrome의 `load` 이벤트보다 늦게 끝날 때가 많습니다. GitHub는 2.0초와 0.6초, MDN은 1.5초와 0.3초였습니다.

조작 한 번의 왕복 시간과 할 일 추가·완료·삭제 작업의 출력량입니다. mote와 agent-browser의 시간에는 CLI 실행이 포함되고, Playwright는 이미 연결된 SDK의 시간입니다.

| 도구 | 클릭 | 입력 | 작업 전체 출력 |
| --- | --- | --- | --- |
| mote | 2.4 ms | 2.1 ms | 121토큰 |
| Playwright `ariaSnapshot()` | 30.0 ms | 3.4 ms | 278토큰 |
| agent-browser `snapshot -i` | 265 ms | 266 ms | 291토큰 |

첫 스냅숏은 Playwright보다 2.0~7.3배 작았습니다. mote는 6,000자에서 자르므로 docs.rs, MDN, GitHub의 차이에는 잘린 분량이 포함됩니다. agent-browser와는 0.7~4.2배로, react.dev에서는 agent-browser가 더 작았습니다.

## 한계

- 표시 여부는 일부 CSS 속성으로 판단하고, 좌표와 크기는 문서 순서로 만든 근삿값입니다. 좌표를 쓰는 드래그, 캔버스로 그린 편집기·지도·게임은 조작할 수 없습니다. 화면 위치로 항목을 채우는 목록은 일부만 나올 수 있습니다.
- WebAssembly, WebGL, WebRTC, Service Worker, SharedWorker가 꼭 필요한 앱은 동작하지 않습니다. 전용 Worker는 동작하지만 페이지와 같은 스레드에서 실행합니다.
- 신뢰할 인증 기관은 내장 목록만 씁니다. 사설 인증서를 쓰는 사이트는 열리지 않습니다.
- `confirm()`에는 기본으로 「확인」을 답하고 결과에 `dialog:` 줄을 출력합니다. 클릭으로 생기는 `confirm()`·`prompt()`·페이지 이탈 확인을 미리 거절하려면 `click <대상> --dismiss`를 사용하십시오.
- 새 창은 자동으로 열지 않습니다. 결과의 `popup:` 줄에 여는 명령이 나옵니다.

## 보안 모델

- 상태 파일은 0600, 디렉터리는 0700 권한이며 소유자가 다르면 거절합니다. 소켓은 같은 사용자만 쓸 수 있습니다. 상태 파일은 암호화하지 않으므로 같은 계정의 다른 프로그램이 읽을 수 있습니다.
- 출처 격리(동일 출처 정책, CORS, SameSite, iframe `sandbox`)는 한 프로세스 안에서 코드로 검사합니다. Chrome과 같은 프로세스 샌드박스가 없으므로 JavaScript 엔진의 취약점이 악용되면 데몬의 권한이 모두 노출됩니다. 신뢰하지 않는 사이트를 열 때는 권한이 적은 계정이나 컨테이너에서 실행하십시오.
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

시험은 로컬 서버와 `tests/fixtures`만 쓰므로 인터넷이 필요 없습니다. 구조와 설계 이유는 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)에, 다른 브라우저와 비교해 측정하는 방법은 [bench/README.md](bench/README.md)에 있습니다.
