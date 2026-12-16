# OKF-WikiBuilder

문서 폴더(PDF · DOCX · HWP · PPTX …)를 **OKF 지식 번들**(LLM 이 읽는 마크다운 위키)로 만드는 라이브러리입니다.
Rust 로 짠 하나의 DLL(`okf_builder`)이고, C ABI 라서 Python · Java · C# 등 어디서나 부를 수 있습니다.

- 파싱 : [Struct-DocParse](https://github.com/kobongsoo/Struct-DocParse-OCR-rust) DLL(`struct_docparse`, 0.7.0 이상)을 실행 중에 불러 씁니다.
- 형식 : OKF 0.3 (형식 프로필로 판을 바꿀 수 있음)
- 구조 계획 · 요약 개념 : OpenAI 호환 chat 서버(로컬 LLM 가능) 또는 호스트가 넘기는 콜백

## 세 가지 원칙

1. **LLM 은 원문을 고쳐 쓰지 않습니다.** 조항 · 절 · 사례 개념의 본문은 원문 블록을 그대로 옮깁니다.
2. **요약 개념의 모든 주장은 인용 검사를 통과해야 합니다.** 인용문이 원문에 글자 그대로 있고, 숫자가 원문에 있어야 남깁니다.
3. **구조 · 폴더 · 파일 이름 · 링크는 코드가 정합니다.** LLM 은 닫힌 목록에서 고르기만 하고(종류 · 단위 표시 · 주제),
   코드가 검사한 뒤 잠금 파일(`okf.lock.json`)에 박아 같은 원본이면 늘 같은 id 가 나옵니다.

## 흐름

```
원본 폴더 → ① 파싱(sdp) → ② 요약표 → ③ 구조 계획[LLM+검사, 잠금] → ④ 구조 만들기[규칙, 원문 그대로]
         → ⑤ 판 잇기 → ⑥ 요약 개념[LLM+인용 검사] → ⑦ 쓰기(증분) · index.md · log.md → ⑧ OKF 검사 → (⑨ git 로컬 커밋)
```

- 구조 계획 검사 : 목록에 있는 값인지 · 보기 블록이 그 꼴인지 · 제목과 날짜가 원문에 있는지 · 그 표시로 끊으면
  단위가 2개 이상이고 본문의 90% 이상을 덮는지 · 장 표시 순서. 한 번 다시 묻고, 그래도 안 되면 규칙 판정기로 만듭니다.
- 증분 : 내용이 같은 파일은 다시 쓰지 않고, 원본에서 사라진 개념은 지웁니다. LLM 답은 캐시(`.okf-cache/`)에 남습니다.

## 빌드

```bash
cargo build --release -p okfb-ffi -p okfb-cli
# target/release/libokf_builder.dylib (macOS) · libokf_builder.so (Linux) · okf_builder.dll (Windows)
# target/release/okfb (시험 CLI)
```

배포 묶음:

- 지금 플랫폼(macOS · Linux) : `bash scripts/release.sh` (시험 → 빌드 → `dist/okf_builder-<판>-<플랫폼>.tgz`)
- 리눅스 x64 · Windows x64 를 Mac 에서 : `bash scripts/cross-release.sh [linux|windows|all]` (Docker 교차 빌드)
  - 리눅스는 manylinux2014(glibc 2.17 이상에서 돎), Windows 는 MinGW(`x86_64-pc-windows-gnu`, MSVC 런타임 필요 없음)
  - `--test <원본> <파싱캐시> <옵션.json>` 을 주면 Mac · 리눅스 · Windows(Wine)가 만든 번들이 글자 하나까지 같은지 비교

## 시험

```bash
cargo test            # 단위 시험(okfb-core) + CLI 시험(okfb-cli) — sdp · LLM 없이 몇 초
```

내 문서 폴더 + LLM 으로 위키가 만들어지는 과정을 단계별로 보려면 :

```bash
python3 scripts/try_wiki.py ~/문서/회사규정 --out ~/위키/회사 \
    --sdp-lib <libstruct_docparse 경로> --llm-url http://localhost:8000/v1/chat/completions --files 복리후생
```

자세한 방법(따라 하기 · 화면 읽는 법 · 문제 해결 · 시험 코드 · 교차 빌드)은 [doc/시험방법.md](doc/시험방법.md).

## 다른 프로젝트에 붙이기

C ABI 라서 Python · C · Rust · Java · C# · Node.js 어디서든 부를 수 있습니다.
함수 · 옵션 · 결과 JSON · 언어별 예제(`examples/`)는 [doc/연동설명서.md](doc/연동설명서.md).

## 설정 파일

OKF `.md` 형식(`formats/okf-0.3.yaml`), 문서 종류 표(`kinds/`), 프롬프트(`prompts/`), 주제 목록(`domains/`),
옵션 JSON, 잠금 파일(`okf.lock.json`)이 각각 무엇을 정하는지는 [doc/설정파일.md](doc/설정파일.md).

## 쓰기

### CLI

```bash
export OKFB_SDP_LIB=/path/to/libstruct_docparse.dylib
okfb plan  ./docs --out ./bundle --options options.json   # 계획만 (개념 파일은 쓰지 않고 okf.lock.json 만)
okfb build ./docs --out ./bundle --options options.json   # 만들기 (있으면 증분)
okfb validate ./bundle                                     # OKF 적합성 검사 (부적합이면 종료 코드 3)
okfb validate ./bundle --all --errorbook ./bundle/.okf-lint/errorbook.yaml   # [0.1.2] 경고 전부 + 오류장부(회차 비교)
```

### Python

```python
import sys; sys.path.insert(0, "bindings/python")
from okf_builder import OkfBuilder

with OkfBuilder(options={"kinds": "default", "plan": {"mode": "llm"},
                         "llm": {"url": "http://localhost:8000/v1/chat/completions", "model": "my-model"}}) as builder:
    result = builder.build("./docs", "./bundle",
                           progress=lambda stage, done, total, item: print(stage, done, total, item))
    print(result["counts"], result["conformant"])
```

호스트가 LLM 을 직접 부르려면 `OkfBuilder(..., llm=lambda request: openai_style_response_dict)`.

### C

`include/okf_builder.h` 를 봅니다. 문자열은 UTF-8, DLL 이 돌려준 `char*` 는 `okfb_free` 로 돌려주고,
반환값은 상태 코드(`OKFB_OK = 0`)입니다. 결과는 JSON 입니다.

## 옵션 (요점)

| 키 | 뜻 |
|---|---|
| `sdp.lib` | struct_docparse 경로 (비면 환경변수 `OKFB_SDP_LIB`) |
| `llm.url` · `llm.model` · `llm.label` | OpenAI 호환 chat 주소 · 모델 · 기록에 남길 짧은 이름 |
| `llm.api_key_env` | API 키가 든 **환경변수 이름** (키 자체는 옵션으로 받지 않음) |
| `llm.required` | true 면 LLM 이 안 될 때 실패, false(기본)면 규칙으로 물러섬 |
| `kinds` | 문서 종류 표 : `default`(종류별 폴더) · `company-v1` · 파일 경로 |
| `plan.mode` | `llm`(기본) · `rule`(LLM 없이) · `locked`(잠긴 계획만, 새 문서는 규칙 — CI 용) |
| `bundle.domains` | 주제 목록 (파일 경로 또는 배열, 예 : `domains/example.yaml`) — 태그와 루트 index 묶음에만 쓰고 경로에는 넣지 않음 |
| `format.okf_version` · `format.profile` | 쓸 OKF 판 · 바깥 형식 프로필 |
| `git.commit` · `git.init` | 번들 폴더에 **로컬 커밋만** (기본 끔, push 없음) |
| `host.*` | 확장 키 접두어(`x-…-`) · 출처 표기 · 생성기 이름 |

호출 옵션 : `files`(이 글이 든 원본만) · `only`(`structure`) · `force_llm` · `replan`(잠금 계획을 무시할 원본) · `dry_run` · `source_root` · `now`.

## 잠금 파일 `okf.lock.json`

- 같은 내용(sha256)의 원본은 잠긴 계획을 그대로 써서 LLM 을 부르지 않습니다.
- 내용이 바뀐 원본은 다시 묻되 종류 · 제목은 잠긴 값을 지켜 id 가 바뀌지 않습니다.
- 사람이 `plan_source` 를 `override` 로 고친 항목은 언제나 그 값을 씁니다.
- `replan` 으로 다시 정해 id 가 바뀌면 결과 JSON 의 `id_changes` 와 `log.md` 에 남습니다.

## 하지 않는 것

- 원격 git(push · pull · remote), 계정 · 토큰 · URL 받기
- API 키를 옵션으로 받기 (환경변수 이름만)
- 원문을 요약해 바꿔 쓰기

## 라이선스

MIT
