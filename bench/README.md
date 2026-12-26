# 브라우저 비교 측정

2026-12-26 측정의 원본 표는 [results-2026-12-26.md](results-2026-12-26.md)에 있습니다.

Node.js 22 이상과 브라우저 실행 파일이 필요합니다. 기본 엔진은 mote와 Chrome입니다. `--fixtures`를 쓰면 외부 CDN 없이 측정할 수 있습니다.

```sh
node bench/run.mjs https://news.ycombinator.com/ > pages.json
node bench/run.mjs --tabs 10 https://news.ycombinator.com/ https://docs.rs/ https://vuejs.org/
export MOTE_BENCH_TOOLS="$(mktemp -d -p "${XDG_RUNTIME_DIR:-/var/tmp}" mote-tools.XXXXXX)"
npm_config_cache="$MOTE_BENCH_TOOLS/cache" npm install --prefix "$MOTE_BENCH_TOOLS" --no-save --no-package-lock --ignore-scripts playwright-core@1.66.1 agent-browser@0.45.1 js-tiktoken@1.0.21
node bench/run.mjs --report results.md --engines mote,chrome --fixtures snapshot.html > results.json
```

조합마다 새 프로필을 쓰고 엔진 순서를 바꿔 3회 측정합니다. 중앙값은 stderr 표와 stdout JSON에, 원본 표본은 JSON에 나옵니다.
Chrome은 구성 요소와 최적화 모델의 백그라운드 다운로드를 끄고, 같은 프로필을 한 번 열었다 종료한 뒤 실제 GPU로 측정합니다. 예열은 측정에 넣지 않습니다.
`open ms`는 mote 명령 반환 또는 CDP의 load 이벤트까지 걸린 시간입니다. `body ms`는 별도 재탐색에서 본문 32자 이상을 약 25ms 간격으로 처음 관측한 시간이며, 페인트 시각이나 콜드 캐시 시간은 아닙니다.
Linux는 PSS, 익명 private 매핑의 전용 메모리, 전체 Private_Dirty + SwapPss를 함께 표시합니다. macOS는 RSS만 표시합니다. 메모리 표본이 누락되면 배수를 내지 않습니다.
`--tabs`는 URL을 순환하며 같은 브라우저에 탭을 엽니다. 탭당 증가량은 `(전체 PSS − 첫 탭 PSS) / (탭 수 − 1)`이며, macOS는 RSS를 씁니다.
`--actions`는 같은 로컬 화면에 100회씩 클릭·입력한 왕복 시간의 중앙값을 냅니다. mote와 `npx agent-browser`는 CLI 실행 비용을 포함하고 Playwright는 연결된 SDK 비용만 잽니다.
`--tokens`는 mote 스냅숏·diff, Playwright `ariaSnapshot()`, `agent-browser snapshot -i`와 작업 응답을 각각 합산합니다. `cl100k_base`를 쓸 수 없으면 UTF-8 바이트 수를 4로 나눈 근사치이며, 출력의 정보량은 서로 다릅니다.
`--report`는 기본 5개 엔진, 10탭, 조작·토큰을 한 번에 잽니다. 본문과 URL을 Chrome과 대조한 경우에만 배수를 표시합니다. `--trials`, `--idle-ms`, `--action-count`는 스모크용입니다.
