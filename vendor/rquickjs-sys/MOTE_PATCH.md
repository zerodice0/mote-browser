# mote 엔진 변경

이 디렉터리는 crates.io의 `rquickjs-sys` 0.15.0을 바탕으로 합니다. 원본은 [rquickjs의 `sys` 디렉터리](https://github.com/DelSkayn/rquickjs/tree/65683b3eb73a1818287357ddf2c3fddd23d281d4/sys)에 있습니다. 내장 엔진은 QuickJS-ng 0.18.0입니다. 두 프로젝트는 MIT 라이선스를 사용합니다. QuickJS-ng의 저작권과 라이선스 전문은 `quickjs/LICENSE`에 있습니다.

- 파서는 함수 원문의 범위만 기록합니다. 컴파일러는 한 입력에서 필요한 원문 범위를 한 번 복사하고, 함수는 참조 계수로 소유권을 공유합니다. `Function.prototype.toString()`과 디버그 출력은 각 함수의 길이를 사용합니다. 기존 바이트코드 형식은 유지합니다. 역직렬화할 때는 파일에 저장된 함수별 범위를 복구합니다.
- 탭이 마지막 활성 명령 뒤 2초 동안 유휴 상태여서 동결되면 엔진은 64 KiB 이상인 공유 원문을 압축하고 객체마다 쓰지 않는 속성 배열 공간을 반환합니다. 함수 원문이 필요하면 해당 범위까지만 풉니다.
- 빈 객체는 속성을 추가할 때 배열을 할당합니다. 함수의 상수 및 클로저 메타데이터는 같은 메모리 블록의 위치로 찾습니다. 속성 동작과 바이트코드 저장 형식은 바뀌지 않습니다.
- 이스케이프가 없는 일반 ASCII 식별자는 파서 입력에서 직접 읽습니다. 새 식별자를 저장할 때 이미 계산한 문자열 해시를 재사용합니다. 유니코드, 이스케이프, 비공개 식별자는 기존 경로를 사용합니다.
- Atom 해시 테이블은 실제 버킷에 들어간 항목만 세고 부하율이 1.25에 도달하면 확장합니다. Shape는 버킷 수가 바뀔 때 해시 시프트를 계산합니다.
- Linux 릴리스 빌드에서는 지원하는 컴파일러에 `-fno-semantic-interposition`과 `-fno-plt`를 전달합니다.
- CallSite는 함수 객체나 `this`를 반환하지 않습니다. 함수 이름과 소스 위치는 유지합니다.
- 네이티브 Base64 함수가 각 JS 컨텍스트의 `DOMException` 프로토타입을 설치하고 초기화 오류를 반환합니다.
- 메모리 통계는 실제로 할당한 속성 배열 용량을 반영합니다. mote에서 엔진의 현재 할당량을 조회하는 함수도 추가했습니다.
- Cargo는 동봉한 C 소스와 헤더가 바뀌면 엔진을 다시 빌드합니다.
- `build.rs`와 `src/lib.rs`에서 지원하지 않는 플랫폼의 빌드 경로를 제거했습니다. 기존 네이티브 바인딩은 macOS arm64·x86_64와 Linux aarch64·x86_64(GNU 및 musl)용만 남겼습니다.

## 원본 배포본에서 제외한 파일

- `quickjs/`: Cargo 빌드가 사용하지 않는 `tests/`, `examples/`, `docs/`, `gen/`, `.github/`, Git 설정, CMake·Make·Meson 설정, CLI·REPL·standalone·WASI 프로그램과 매뉴얼, API·C·C++·정규식 시험, 퍼저, `run-test262`와 테스트 설정, 유니코드·버전·내장 헤더 생성 도구 및 입력을 제외했습니다. 빌드에 쓰는 C 소스와 헤더, `LICENSE`, `README.md`는 유지했습니다.
- `src/`: 지원 대상 외의 `bindings/*.rs`와 32비트 인라인 구현인 `inlines/ptr_32_nan_boxing.rs`를 제외했습니다.
- crate 루트: `wasm-shim/`, `vendor/wasi-libc/`, `Makefile`, `.gitignore`, `Cargo.toml.orig`, 배포 메타데이터 및 별도 `Cargo.lock`을 제외했습니다. Cargo가 읽는 `Cargo.toml`에는 원본 출처를 표시했습니다.

## mote 회귀 시험

함수 원문과 스택 격리의 C 회귀 시험은 `mote-source-test.c`에 있습니다. 이 디렉터리에서 AddressSanitizer로 실행합니다.

```sh
clang -O1 -g -fsanitize=address -fno-omit-frame-pointer -D_GNU_SOURCE \
  -Iquickjs mote-source-test.c quickjs/quickjs.c quickjs/dtoa.c \
  quickjs/libregexp.c quickjs/libunicode.c -lm -lz -pthread -o "$WORK/mote-source-test"
ASAN_OPTIONS=detect_leaks=1 "$WORK/mote-source-test"
```
