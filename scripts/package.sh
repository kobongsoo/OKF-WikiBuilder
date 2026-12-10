#!/usr/bin/env bash
#------------------------------------------------------------------
# 배포 묶음 만들기 — release.sh · cross-release.sh 가 같이 씀
#   사용: bash scripts/package.sh <플랫폼> <라이브러리> <CLI> [판 글]
#   예  : bash scripts/package.sh linux-x64 target/linux-x64/libokf_builder.so target/linux-x64/okfb
#   => dist/okf_builder-<판>-<플랫폼>.tgz (Windows 는 .zip) + .sha256
#   => 종류 표 · 형식 프로필 · 프롬프트는 DLL 에 박혀 있어 따로 넣지 않는다
#------------------------------------------------------------------
set -euo pipefail
cd "$(dirname "$0")/.."
die() { echo "[실패] $*" >&2; exit 1; }

PLATFORM="${1:?플랫폼}"; LIB="${2:?라이브러리}"; CLI="${3:?CLI}"
VER_CRATE="$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)"/\1/')"
VERSION="${4:-$VER_CRATE}"
[ -f "$LIB" ] || die "라이브러리 없음: $LIB"
[ -f "$CLI" ] || die "CLI 없음: $CLI"

NAME="okf_builder-$VER_CRATE-$PLATFORM"
STAGE="dist/$NAME"
rm -rf "$STAGE" && mkdir -p "$STAGE/lib" "$STAGE/bin" "$STAGE/include" "$STAGE/bindings" "$STAGE/domains"
cp "$LIB" "$STAGE/lib/"
# Windows MinGW 가져오기 라이브러리 (.dll.a) 가 옆에 있으면 같이
if [ -f "${LIB%.dll}.dll.a" ]; then cp "${LIB%.dll}.dll.a" "$STAGE/lib/"; fi
if [ -f "$(dirname "$LIB")/libokf_builder.dll.a" ]; then cp "$(dirname "$LIB")/libokf_builder.dll.a" "$STAGE/lib/"; fi
cp "$CLI" "$STAGE/bin/"
cp include/okf_builder.h include/okf_builder.def "$STAGE/include/"
cp -R bindings/python bindings/rust "$STAGE/bindings/"
cp domains/example.yaml "$STAGE/domains/"
cp README.md LICENSE "$STAGE/"
# [bong][2026-12-10] 연동설명서 · 예제 · 따라 하기 도우미 (doc/연동설명서.md)
mkdir -p "$STAGE/doc" "$STAGE/examples" "$STAGE/scripts"
cp doc/연동설명서.md doc/설정파일.md "$STAGE/doc/"
cp -R examples/python examples/c examples/rust "$STAGE/examples/"
rm -rf "$STAGE/examples/rust/target" "$STAGE/examples/rust/Cargo.lock"
cp scripts/try_wiki.py "$STAGE/scripts/"
# 군더더기 (파이썬 캐시 · macOS 폴더 정보)
find "$STAGE" -name '__pycache__' -prune -exec rm -rf {} +
find "$STAGE" -name '.DS_Store' -delete
echo "$VERSION" > "$STAGE/VERSION"

# 묶기 (Windows 는 zip)
case "$PLATFORM" in
    windows-*)
        OUT="dist/$NAME.zip"; rm -f "$OUT"
        (cd dist && zip -qr "$NAME.zip" "$NAME") ;;
    *)
        OUT="dist/$NAME.tgz"
        tar -czf "$OUT" -C dist "$NAME" ;;
esac
shasum -a 256 "$OUT" | tee "$OUT.sha256"
echo "완료: $OUT"
