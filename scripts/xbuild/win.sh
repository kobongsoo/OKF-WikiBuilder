#!/bin/bash
#------------------------------------------------------------------
# Windows x64 교차 빌드 (MinGW, x86_64-pc-windows-gnu) · Wine 시험 — 컨테이너 안에서 (debian:trixie)
#   /x = 호스트 ~/.okfb-xbuild  (src · test · out-win)
#   => QEMU 에뮬레이션에서 mingw gcc 가 가끔 SIGSEGV 로 죽어 ccretry.sh 로 3번까지 다시
#   => Wine 은 trixie(Wine 10) — bookworm 의 Wine 8 은 bcryptprimitives.dll 이 없어 Rust exe 가 안 뜸
#------------------------------------------------------------------
set -e
export DEBIAN_FRONTEND=noninteractive
dpkg --add-architecture i386 >/dev/null 2>&1 || true
apt-get update -qq >/dev/null && apt-get install -y -qq curl gcc libc6-dev gcc-mingw-w64-x86-64 binutils-mingw-w64-x86-64 wine wine64 python3 zip >/dev/null 2>&1
curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --target x86_64-pc-windows-gnu >/dev/null 2>&1
source $HOME/.cargo/env
cd /x/src
echo "* $(rustc --version) · $(x86_64-w64-mingw32-gcc --version | head -1)"

# 1) 빌드
cat > /x/ccretry.sh <<'CC'
#!/bin/bash
for attempt in 1 2 3; do x86_64-w64-mingw32-gcc "$@" && exit 0; done
exit 1
CC
chmod +x /x/ccretry.sh
export CC_x86_64_pc_windows_gnu=/x/ccretry.sh CARGO_TARGET_DIR=/x/tgt-win
# QEMU 에서 리눅스용 cc(빌드 스크립트 링크)도 가끔 죽음 (exit 4) → cargo 는 이어서 빌드하므로 3번까지 다시
for attempt in 1 2 3; do
    if cargo build --release --target x86_64-pc-windows-gnu -p okfb-ffi -p okfb-cli > /x/win-build.log 2>&1; then
        grep -E "Finished" /x/win-build.log | tail -1
        break
    fi
    echo "* 빌드 실패 ${attempt}번째 — 다시: $(grep -E '^error' /x/win-build.log | head -2 | tr '\n' ' ')"
done
R=$CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release
rm -rf /x/out-win && mkdir -p /x/out-win
cp $R/okf_builder.dll $R/okfb.exe /x/out-win/
cp $R/libokf_builder.dll.a /x/out-win/ 2>/dev/null || true

# 2) 확인 — DLL 의존 · 내보낸 함수 · Wine 으로 실행
echo "* DLL 의존: $(x86_64-w64-mingw32-objdump -p $R/okf_builder.dll | grep 'DLL Name' | awk '{print $3}' | sort -u | tr '\n' ' ')"
echo "* 내보낸 okfb_ 함수: $(x86_64-w64-mingw32-objdump -p $R/okf_builder.dll | grep -o 'okfb_[a-z_]*' | sort -u | wc -l)"
export WINEDEBUG=-all WINEPREFIX=/root/.wine XDG_RUNTIME_DIR=/tmp
# 로케일이 POSIX 면 Wine 이 한글 파일 · 폴더 이름을 못 바꿔 읽지 못함 ('원본 파일이 없음') → UTF-8 로
export LANG=C.UTF-8 LC_ALL=C.UTF-8
W=$(command -v wine64 || command -v wine)
$W wineboot -i >/dev/null 2>&1 || true
$W /x/out-win/okfb.exe version

# 3) 같은 원본 · 파싱 캐시로 번들 만들기 (호스트가 Mac 결과와 비교)
if [ -d /x/test/src ]; then
    B=/x/out-win/bundle
    mkdir -p $B/.okf-cache && cp -r /x/test/cache/parse $B/.okf-cache/
    printf '%s' '{"source_root": "Z:\\x\\test\\src", "now": "2026-01-01T00:00:00+09:00"}' > /x/out-win/call.json
    $W /x/out-win/okfb.exe build 'Z:\x\test\src' --out 'Z:\x\out-win\bundle' --options 'Z:\x\test\options.json' --call 'Z:\x\out-win\call.json' > /x/out-win/build.json || true
    python3 -c "import json; r=json.load(open('/x/out-win/build.json')); print('* 시험 번들', r['counts']['documents'], '문서 ·', r['counts']['added'], '파일 · 적합', r['conformant'])" || tail -5 /x/out-win/build.json
fi
echo "* 끝"
