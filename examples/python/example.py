#----------------------------------------------------------------------
# okf_builder Python 예제 — 문서 폴더 → OKF 위키 번들
# - 설치 : 추가 패키지 없음 (표준 라이브러리만). 바인딩 = bindings/python/okf_builder
# - 실행 : python3 example.py <문서폴더> <위키폴더>                       (LLM 없이 규칙으로)
#          python3 example.py <문서폴더> <위키폴더> --llm <chat 주소>     (DLL 이 LLM 을 HTTP 로 부름)
#          python3 example.py <문서폴더> <위키폴더> --host-llm <chat 주소> (이 프로그램이 LLM 을 대신 부름 — 콜백)
# - 환경변수 : OKFB_LIB = libokf_builder 경로 (없으면 묶음의 lib/ 에서 찾음)
#              OKFB_SDP_LIB = libstruct_docparse 경로
# - 출처 : include/okf_builder.h (ABI 1), doc/연동설명서.md
#----------------------------------------------------------------------

import argparse
import json
import os
import sys
import urllib.request

#----------------------------------------------------------------------
# 바인딩 찾기 — 배포 묶음(examples/python → bindings/python) 또는 저장소
#----------------------------------------------------------------------
HERE = os.path.dirname(os.path.abspath(__file__))
PACKAGE_ROOT = os.path.dirname(os.path.dirname(HERE))   # 묶음 · 저장소 루트
sys.path.insert(0, os.path.join(PACKAGE_ROOT, 'bindings', 'python'))
from okf_builder import OkfBuilder, OkfbError, OKFB_EINVALID  # noqa: E402

# DLL 경로 기본값 — 묶음의 lib/ (OKFB_LIB 를 주면 그것)
LIB_NAMES = {'darwin': 'libokf_builder.dylib', 'win32': 'okf_builder.dll'}
LIB_NAME = LIB_NAMES.get(sys.platform, 'libokf_builder.so')


#------------------------------------------------------------------
# 진행 콜백 — stage = 'parse' | 'plan' | 'summary'
# -out: True = 계속, False = 멈춤 (OKFB_ECANCELLED)
#------------------------------------------------------------------
def on_progress(stage:str, done:int, total:int, item:str)->bool:
    print(f'  {stage:8} {done + 1}/{total}  {item}', flush=True)
    return True


#------------------------------------------------------------------
# 로그 콜백 — level 0=정보 1=경고 2=오류
#------------------------------------------------------------------
def on_log(level:int, message:str):
    if level >= 1:
        print(f'  [log {level}] {message}')


#------------------------------------------------------------------
# 호스트 LLM 함수 만들기 — DLL 이 OpenAI chat 요청 dict 를 주면 응답 dict 를 돌려줌
# => 사내 게이트웨이 · 인증 · 사용량 기록 등을 호스트가 맡고 싶을 때 쓰는 방식
# -in : chat_url = 'http://127.0.0.1:8085/v1/chat/completions'
#------------------------------------------------------------------
def make_host_llm(chat_url:str):
    def call_llm(request:dict)->dict:
        # DLL 이 만든 요청을 그대로 보냄 (여기서 헤더 · 모델 이름을 바꿔도 됨)
        body = json.dumps(request, ensure_ascii=False).encode('utf-8')
        http_request = urllib.request.Request(chat_url, data=body, headers={'Content-Type': 'application/json'})
        with urllib.request.urlopen(http_request, timeout=600) as response:
            answer = json.loads(response.read().decode('utf-8'))
        print(f'  [host-llm] 요청 메시지 {len(request.get("messages", []))}개 → 응답 {len(json.dumps(answer))}자')
        return answer  # OpenAI chat 응답 꼴 그대로 ({"choices": [{"message": {"content": …}}]})
    return call_llm


#------------------------------------------------------------------
# 서버에 올라온 모델 이름 하나 (OpenAI /v1/models)
#------------------------------------------------------------------
def first_model(chat_url:str)->str:
    models_url = chat_url.replace('/chat/completions', '/models')
    with urllib.request.urlopen(models_url, timeout=10) as response:
        data = json.loads(response.read().decode('utf-8'))
    return data['data'][0]['id']


def main():
    parser = argparse.ArgumentParser(description='okf_builder Python 예제')
    parser.add_argument('src', help='문서 폴더')
    parser.add_argument('out', help='위키(번들) 폴더')
    parser.add_argument('--llm', default='', help='LLM chat 주소 — DLL 이 HTTP 로 부름')
    parser.add_argument('--host-llm', default='', help='LLM chat 주소 — 이 프로그램이 콜백으로 대신 부름')
    parser.add_argument('--files', nargs='*', default=[], help='이 글이 이름에 든 파일만')
    args = parser.parse_args()

    # 1) 옵션
    options:dict = {'plan': {'mode': 'rule'}, 'summary': {'enabled': False}}  # LLM 없이
    llm_url = args.llm or args.host_llm
    if llm_url:
        model = first_model(llm_url)
        options = {
            'plan': {'mode': 'llm'},
            'summary': {'enabled': True},
            'llm': {'url': llm_url, 'model': model, 'label': os.path.basename(model.rstrip('/'))},
        }
    lib_path = os.environ.get('OKFB_LIB', '') or os.path.join(PACKAGE_ROOT, 'lib', LIB_NAME)

    # 2) 열기 → 만들기 → 검사
    call:dict = {}
    if args.files:
        call['files'] = args.files
    try:
        host_llm = make_host_llm(args.host_llm) if args.host_llm else None
        with OkfBuilder(options=options, lib_path=lib_path, log=on_log, llm=host_llm) as builder:
            print(f'* okf_builder {builder.version()}')
            try:
                result = builder.build(args.src, args.out, call=call, progress=on_progress)
            except OkfbError as error:
                if error.code != OKFB_EINVALID:
                    raise
                result = error.result  # 번들은 썼지만 형식 검사 실패 → 결과는 있음
            counts = result['counts']
            print(f'* 문서 {counts["documents"]} · 구조 개념 {counts["structure_concepts"]} · 요약 개념 {counts["summary_concepts"]} · 적합 {result["conformant"]}')
            report = builder.validate(args.out)
            print(f'* 검사: 적합 {report["conformant"]} · 오류 {report["error_count"]} · 경고 {report["warning_count"]}')
    except OkfbError as error:
        print(f'[error] {error}')
        sys.exit(1)


if __name__ == '__main__':
    main()
