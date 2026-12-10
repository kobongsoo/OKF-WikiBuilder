#!/bin/bash
#------------------------------------------------------------------
# 리눅스 x64 빌드 · 시험 — 컨테이너 안에서 (manylinux2014 = CentOS 7, glibc 2.17)
#   /x = 호스트 ~/.okfb-xbuild  (src · test · out-linux)
#   cross-release.sh 가 부른다. 직접 쓰지 않음.
#------------------------------------------------------------------
set -e
curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null 2>&1
source $HOME/.cargo/env
cd /x/src
echo "* $(uname -m) $(ldd --version | head -1) $(rustc --version)"

# 1) 단위 시험 · 빌드
export CARGO_TARGET_DIR=/x/tgt-linux
cargo test --release -p okfb-core 2>&1 | grep 'test result' | head -1
cargo build --release -p okfb-ffi -p okfb-cli 2>&1 | grep -E "^error|Finished" | tail -3
R=$CARGO_TARGET_DIR/release
rm -rf /x/out-linux && mkdir -p /x/out-linux && cp $R/libokf_builder.so $R/okfb /x/out-linux/

# 2) 확인 — glibc 요구 · 판 · Python 바인딩
echo "* glibc 요구: $(objdump -T $R/libokf_builder.so $R/okfb | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1)"
$R/okfb version
PY=/opt/python/cp311-cp311/bin/python
OKFB_LIB=$R/libokf_builder.so PYTHONPATH=bindings/python $PY -c "
from okf_builder import OkfBuilder
with OkfBuilder(options={}) as builder:
    print('* DLL', builder.version())
"

# 3) 같은 원본 · 파싱 캐시로 번들 만들기 (호스트가 Mac 결과와 비교)
if [ -d /x/test/src ]; then
    B=/x/out-linux/bundle
    mkdir -p $B/.okf-cache && cp -r /x/test/cache/parse $B/.okf-cache/
    echo '{"source_root": "/x/test/src", "now": "2026-01-01T00:00:00+09:00"}' > /x/out-linux/call.json
    $R/okfb build /x/test/src --out $B --options /x/test/options.json --call /x/out-linux/call.json > /x/out-linux/build.json
    $PY -c "import json; r=json.load(open('/x/out-linux/build.json')); print('* 시험 번들', r['counts']['documents'], '문서 ·', r['counts']['added'], '파일 · 적합', r['conformant'])"
fi
echo "* 끝"
