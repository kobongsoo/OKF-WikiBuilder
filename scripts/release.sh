#!/usr/bin/env bash
#------------------------------------------------------------------
# 릴리스 (macOS · Linux) — 시험 · 빌드 · 확인 · 배포 묶음(dist/okf_builder-<판>-<플랫폼>.tgz)
#   1) Cargo.toml 버전 + git 해시로 판 이름 (커밋 안 한 변경이 있으면 -dirty)
#   2) cargo test --release -p okfb-core
#   3) cargo build --release -p okfb-ffi -p okfb-cli
#   4) 확인 : okfb version · Python 바인딩으로 DLL 열기
#   5) 묶기 : scripts/package.sh (라이브러리 · okfb · 헤더 · Python 바인딩 · domains/example.yaml · README · LICENSE)
#   => 종류 표 · 형식 프로필 · 프롬프트는 DLL 에 박혀 있어 따로 넣지 않는다
#   => 리눅스 · Windows 묶음을 Mac 에서 만들 때는 scripts/cross-release.sh (Docker)
#
#   사용: bash scripts/release.sh [--skip-test]
#------------------------------------------------------------------
set -euo pipefail
cd "$(dirname "$0")/.."
die() { echo "[실패] $*" >&2; exit 1; }
step() { echo ""; echo "── $* ──"; }

SKIP_TEST=""
for a in "$@"; do
    case "$a" in
        --skip-test) SKIP_TEST=1 ;;
        *) die "모르는 옵션: $a" ;;
    esac
done

# 1) 판 이름 · 플랫폼
VER_CRATE="$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)"/\1/')"
HASH="$(git rev-parse --short HEAD 2>/dev/null || echo nogit)"
if [ -n "$(git status --porcelain --untracked-files=no 2>/dev/null)" ]; then HASH="$HASH-dirty"; fi
VERSION="$VER_CRATE+$HASH"
case "$(uname -s)-$(uname -m)" in
    Darwin-arm64)  PLATFORM="macos-arm64";  LIB="libokf_builder.dylib" ;;
    Darwin-x86_64) PLATFORM="macos-x64";    LIB="libokf_builder.dylib" ;;
    Linux-x86_64)  PLATFORM="linux-x64";    LIB="libokf_builder.so" ;;
    Linux-aarch64) PLATFORM="linux-arm64";  LIB="libokf_builder.so" ;;
    *) die "모르는 플랫폼: $(uname -s)-$(uname -m)" ;;
esac
echo "== 릴리스 $VERSION ($PLATFORM) =="

# 2) 단위 시험
if [ -n "$SKIP_TEST" ]; then
    step "단위 시험 건너뜀"
else
    step "단위 시험"
    mkdir -p target
    cargo test --release -p okfb-core > target/release-test.log 2>&1 || { tail -30 target/release-test.log; die "cargo test — target/release-test.log"; }
    grep 'test result' target/release-test.log | head -1
fi

# 3) 빌드
step "빌드"
cargo build --release -p okfb-ffi -p okfb-cli || die "cargo build"

# 4) 확인
step "확인"
./target/release/okfb version || die "okfb version"
PY=$(command -v python3 || command -v python) || die "python3 가 없습니다"
OKFB_LIB="$PWD/target/release/$LIB" PYTHONPATH=bindings/python "$PY" -c "
from okf_builder import OkfBuilder
with OkfBuilder(options={}) as builder:
    print('DLL', builder.version(), '· 판', [item['okf_version'] for item in builder.formats()['formats']])
" || die "Python 바인딩으로 DLL 열기"

# 5) 묶기
step "묶기"
bash scripts/package.sh "$PLATFORM" "target/release/$LIB" target/release/okfb "$VERSION"
