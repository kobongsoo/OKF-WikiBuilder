#!/usr/bin/env bash
#------------------------------------------------------------------
# 리눅스 · Windows 묶음을 Mac 에서 만들기 (Docker 교차 빌드)
#   - 리눅스 x64 : quay.io/pypa/manylinux2014_x86_64 (glibc 2.17) — amd64 에뮬레이션이라 느림 (약 20~30분)
#   - Windows x64 : debian:trixie + MinGW (x86_64-pc-windows-gnu), Wine 으로 실행 시험 (MSVC 빌드 아님)
#   - 작업 폴더 ~/.okfb-xbuild (Colima 는 홈 폴더만 마운트)
#   - 시험 자료를 주면 Mac · 리눅스 · Windows 가 만든 번들이 글자 하나까지 같은지 비교
#
#   사용: bash scripts/cross-release.sh [linux|windows|all] [--test <원본폴더> <파싱캐시폴더> <옵션.json>]
#   => 파싱캐시폴더 = 그 원본으로 만든 번들의 .okf-cache/parse (sdp 없이 시험하려고)
#   => 옵션은 LLM 없이 : {"plan": {"mode": "rule"}, "summary": {"enabled": false}, ...}
#------------------------------------------------------------------
set -euo pipefail
cd "$(dirname "$0")/.."
die() { echo "[실패] $*" >&2; exit 1; }
step() { echo ""; echo "── $* ── $(date +%T)"; }

TARGETS="all"; TEST_SRC=""; TEST_CACHE=""; TEST_OPTIONS=""
while [ $# -gt 0 ]; do
    case "$1" in
        linux|windows|all) TARGETS="$1"; shift ;;
        --test) TEST_SRC="$2"; TEST_CACHE="$3"; TEST_OPTIONS="$4"; shift 4 ;;
        *) die "모르는 인자: $1" ;;
    esac
done
command -v docker >/dev/null || die "docker 가 없습니다 (Colima: colima start)"
docker info >/dev/null 2>&1 || die "docker 가 꺼져 있습니다 (colima start)"

VER_CRATE="$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)"/\1/')"
HASH="$(git rev-parse --short HEAD 2>/dev/null || echo nogit)"
VERSION="$VER_CRATE+$HASH"
W="$HOME/.okfb-xbuild"
mkdir -p "$W"

# 1) 소스 복사 (빌드 결과 · 비공개 시험 자료 · 캐시는 뺌)
step "소스 복사 → $W/src"
# => 수정 시각은 옮기지 않고(-t 없음) 내용이 바뀐 파일만 씀(--checksum)
#    수정 시각을 그대로 옮기면 지난 빌드보다 '옛날' 파일로 보여 cargo 가 다시 빌드하지 않는 일이 있었음
rsync -rlp --checksum --delete --exclude target --exclude dist --exclude tests/private --exclude '.okf-cache' --exclude '__pycache__' --exclude .git ./ "$W/src/"

# 2) 시험 자료 + Mac 기준 번들
if [ -n "$TEST_SRC" ]; then
    step "시험 자료 · Mac 기준 번들"
    rm -rf "$W/test" "$W/out-mac" && mkdir -p "$W/test/cache" "$W/out-mac/bundle/.okf-cache"
    rsync -a "$TEST_SRC/" "$W/test/src/"
    cp -R "$TEST_CACHE" "$W/test/cache/parse"
    cp "$TEST_OPTIONS" "$W/test/options.json"
    [ -x target/release/okfb ] || cargo build --release -p okfb-cli
    cp -R "$W/test/cache/parse" "$W/out-mac/bundle/.okf-cache/"
    echo "{\"source_root\": \"$W/test/src\", \"now\": \"2026-01-01T00:00:00+09:00\"}" > "$W/out-mac/call.json"
    ./target/release/okfb build "$W/test/src" --out "$W/out-mac/bundle" --options "$W/test/options.json" --call "$W/out-mac/call.json" > "$W/out-mac/build.json"
    python3 -c "import json; r=json.load(open('$W/out-mac/build.json')); print('* Mac 번들', r['counts']['documents'], '문서 ·', r['counts']['added'], '파일')"
else
    rm -rf "$W/test"
fi

# 번들 비교 (캐시는 뺌)
compare_bundle() {
    local other="$1"
    [ -n "$TEST_SRC" ] || return 0
    if diff -r -x .okf-cache "$W/out-mac/bundle" "$other" > "$W/diff.txt"; then
        echo "* Mac 번들과 같음 ($(find "$other" -name '*.md' | wc -l | tr -d ' ')개 md)"
    else
        head -30 "$W/diff.txt"; die "Mac 번들과 다름 — $W/diff.txt"
    fi
}

# 3) 리눅스
if [ "$TARGETS" = "linux" ] || [ "$TARGETS" = "all" ]; then
    step "리눅스 x64 빌드 (manylinux2014, 에뮬레이션)"
    docker run --rm --platform linux/amd64 -v "$W":/x quay.io/pypa/manylinux2014_x86_64 bash /x/src/scripts/xbuild/linux.sh
    compare_bundle "$W/out-linux/bundle"
    bash scripts/package.sh linux-x64 "$W/out-linux/libokf_builder.so" "$W/out-linux/okfb" "$VERSION"
fi

# 4) Windows
if [ "$TARGETS" = "windows" ] || [ "$TARGETS" = "all" ]; then
    step "Windows x64 교차 빌드 (MinGW) · Wine 시험"
    docker run --rm --platform linux/amd64 -v "$W":/x debian:trixie bash /x/src/scripts/xbuild/win.sh
    compare_bundle "$W/out-win/bundle"
    bash scripts/package.sh windows-x64 "$W/out-win/okf_builder.dll" "$W/out-win/okfb.exe" "$VERSION"
fi
step "끝"
ls -la dist/*.tgz dist/*.zip 2>/dev/null || true
