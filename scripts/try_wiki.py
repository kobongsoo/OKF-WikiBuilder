#----------------------------------------------------------------------
# 따라 하기 도우미 — 내 문서 폴더 → (sdp 파싱 → LLM 구조 계획 → 요약 개념) → OKF 위키 번들
# - 설치 : 추가 패키지 없음 (Python 3.8 이상 표준 라이브러리만)
# - 실행 : python3 scripts/try_wiki.py <문서폴더> [<문서폴더> …] --out <번들폴더> \
#              --sdp-lib <libstruct_docparse 경로> --llm-url <http://…/v1/chat/completions> [--llm-model <모델>]
#   예  : python3 scripts/try_wiki.py ~/문서/규정 --out ~/위키/규정 \
#              --sdp-lib ~/sdp/lib/libstruct_docparse.dylib --llm-url http://localhost:8000/v1/chat/completions
# - 환경변수로 줘도 됨 : OKFB_SDP_LIB · OKFB_LLM_URL · OKFB_LLM_MODEL
# - LLM 없이 : --rule (규칙으로만 구조를 만들고 요약 개념은 건너뜀)
# - 몇 개만  : --files 경조사 출장 (이름에 이 글이 든 파일만)
# - 설정 맞추기 : --plan-only (계획 표까지만) · --kinds kinds/회사.yaml · --domains domains/회사.yaml · --replan '*'
# - 출처 : doc/시험방법.md (따라 하기 설명)
#----------------------------------------------------------------------

import argparse
import json
import os
import subprocess
import sys
import time
import urllib.request

#----------------------------------------------------------------------
# 전역 변수들 선언
#----------------------------------------------------------------------
REPO_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))  # 저장소 루트
STAGE_NAMES = {'parse': '파싱', 'plan': '구조 계획(LLM)', 'summary': '요약 개념(LLM)'}  # 진행 단계 이름
MAX_SHOW_FILES = 3  # 결과에서 보여 줄 파일 수 (종류마다)


#----------------------------------------------------------------------
# 화면 출력 도우미
#----------------------------------------------------------------------
def title(text:str):
    print('')
    print('=' * 80)
    print(f' {text}')
    print('=' * 80)


def ok(text:str):
    print(f'  [확인] {text}')


def warn(text:str):
    print(f'  [주의] {text}')


def fail(text:str):
    print(f'  [실패] {text}')
    sys.exit(1)


#------------------------------------------------------------------
# okfb 실행 파일 찾기 => 없으면 cargo 로 빌드
# -out: path:str = okfb 경로
#------------------------------------------------------------------
def find_okfb()->str:
    exe_name = 'okfb.exe' if os.name == 'nt' else 'okfb'
    candidates = [
        os.path.join(REPO_DIR, 'target', 'release', exe_name),  # 저장소에서 빌드한 것
        os.path.join(REPO_DIR, 'bin', exe_name),                # 배포 묶음 안에서 실행할 때
    ]
    for candidate in candidates:
        if os.path.isfile(candidate):
            return candidate
    print('  okfb 가 없어 빌드합니다 (cargo build --release -p okfb-cli, 처음 한 번 몇 분) …')
    result = subprocess.run(['cargo', 'build', '--release', '-p', 'okfb-cli'], cwd=REPO_DIR)
    if result.returncode != 0:
        fail('okfb 빌드 실패 — Rust(cargo)가 설치돼 있는지 확인하세요')
    return candidates[0]


#------------------------------------------------------------------
# LLM 서버에 모델 목록 묻기 (OpenAI 호환 /v1/models)
# -in : chat_url = 'http://localhost:8000/v1/chat/completions'
# -out: models:list = 모델 이름들 (닿지 않으면 None)
#------------------------------------------------------------------
def list_llm_models(chat_url:str):
    models_url = chat_url.replace('/chat/completions', '/models')
    try:
        with urllib.request.urlopen(models_url, timeout=5) as response:
            data = json.loads(response.read().decode('utf-8'))
    except Exception as e:
        print(f'  [error]list_llm_models=>{e}')
        return None
    models:list = []
    for item in data.get('data', []):
        if item.get('loaded') is False:
            continue  # 올라와 있지 않은 모델은 뺌 (mlx 서버 등)
        models.append(item.get('id', ''))
    return models


#------------------------------------------------------------------
# 1단계 : 준비 확인 → 쓸 옵션 dict 만들기
#------------------------------------------------------------------
def check_ready(args)->dict:
    title('1단계 : 준비 확인')

    # 1) okfb
    okfb = find_okfb()
    version = subprocess.run([okfb, 'version'], capture_output=True, text=True).stdout.strip()
    ok(f'okfb : {okfb} ({version})')

    # 2) 문서 폴더
    for folder in args.src:
        if not os.path.isdir(folder):
            fail(f'문서 폴더가 없습니다: {folder}')
        file_count = sum(len(files) for _, _, files in os.walk(folder))
        ok(f'문서 폴더 : {folder} (파일 {file_count}개, 하위 폴더 포함)')
    if args.files:
        ok(f'이름에 {args.files} 가 든 파일만')

    # 3) sdp (문서 파서)
    sdp_lib = args.sdp_lib or os.environ.get('OKFB_SDP_LIB', '')
    if not sdp_lib or not os.path.isfile(sdp_lib):
        fail('sdp 라이브러리 경로가 없습니다 — --sdp-lib 또는 환경변수 OKFB_SDP_LIB '
             '(https://github.com/kobongsoo/Struct-DocParse-OCR-rust/releases 의 lib/libstruct_docparse.*)')
    ok(f'sdp : {sdp_lib}')

    # 4) 옵션 — 파일을 주면 그것, 아니면 여기서 만듦
    if args.options:
        with open(args.options, encoding='utf-8') as file:
            options = json.load(file)
        ok(f'옵션 파일 : {args.options}')
    else:
        folder_name = os.path.basename(os.path.abspath(args.src[0]))
        options = {
            'kinds': args.kinds or 'default',                     # 문서 종류 표 (doc/설정파일.md 2절)
            'plan': {'mode': 'rule' if args.rule else 'llm'},     # 구조 계획 : LLM 또는 규칙
            'summary': {'enabled': not args.rule},                # 요약 개념 (LLM)
            'bundle': {'title': args.title or f'{folder_name} 지식 번들',
                       'description': f'{folder_name} 문서로 만든 OKF 번들', 'license': ''},
        }
        if args.domains:
            options['bundle']['domains'] = args.domains          # 주제 목록 (domains/example.yaml 꼴)
    options.setdefault('sdp', {})['lib'] = sdp_lib
    if args.kinds:
        options['kinds'] = args.kinds  # [bong][2026-12-10] 명령줄 종류 표가 옵션 파일보다 우선

    # 5) LLM
    if options.get('plan', {}).get('mode') == 'rule' and not options.get('summary', {}).get('enabled', True):
        warn('LLM 없이 규칙으로만 만듭니다 (--rule)')
        return {'okfb': okfb, 'options': options}
    llm_url = args.llm_url or os.environ.get('OKFB_LLM_URL', '') or options.get('llm', {}).get('url', '')
    if not llm_url:
        fail('LLM 주소가 없습니다 — --llm-url http://<서버>/v1/chat/completions (LLM 없이 해 보려면 --rule)')
    models = list_llm_models(llm_url)
    if models is None:
        fail(f'LLM 서버에 닿지 않습니다: {llm_url} — 서버를 켜거나 --rule 로 해 보세요')
    llm_model = args.llm_model or os.environ.get('OKFB_LLM_MODEL', '') or options.get('llm', {}).get('model', '')
    if not llm_model and len(models) == 1:
        llm_model = models[0]  # 올라와 있는 모델이 하나면 그것
    if not llm_model:
        fail(f'--llm-model 을 정해 주세요. 서버의 모델: {models}')
    llm = options.setdefault('llm', {})
    llm['url'] = llm_url
    llm['model'] = llm_model
    llm.setdefault('label', os.path.basename(llm_model.rstrip('/')) or 'llm')
    ok(f'LLM : {llm_url}  모델 {llm_model}')
    return {'okfb': okfb, 'options': options}


#------------------------------------------------------------------
# okfb 를 부르고 진행 이벤트(표준 오류 JSON 줄)를 한국어로 보여 줌
# -in : command = okfb 명령 목록
# -out: report:dict = 결과 JSON, code:int = 종료 코드
#------------------------------------------------------------------
def run_with_progress(command:list):
    process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding='utf-8')
    start_time = time.time()
    last_line = ''
    for line in process.stderr:
        line = line.strip()
        if not line.startswith('{'):
            if line:
                print(f'  {line}')  # 오류 글 등
            continue
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        stage = STAGE_NAMES.get(event.get('stage', ''), event.get('stage', ''))
        done = event.get('done', 0) + 1
        total = event.get('total', 0)
        elapsed = int(time.time() - start_time)
        text = f'  [{elapsed:4d}초] {stage} {done}/{total}  {event.get("file", "")}'
        if text != last_line:
            print(text, flush=True)
            last_line = text
    stdout_text = process.stdout.read()
    code = process.wait()
    report:dict = {}
    if stdout_text.strip():
        try:
            report = json.loads(stdout_text)
        except json.JSONDecodeError:
            print(stdout_text[:2000])
    return report, code


#------------------------------------------------------------------
# 호출 옵션 JSON — --files 를 주면 그 이름이 든 파일만
# -out: text:str = '{"files": ["경조사"]}' 또는 '{}'
#------------------------------------------------------------------
def call_json(args)->str:
    call:dict = {}
    if args.files:
        call['files'] = args.files
    if args.replan:
        call['replan'] = args.replan  # [bong][2026-12-10] 잠긴 계획 버리고 다시 ('*' = 전부)
    return json.dumps(call, ensure_ascii=False)


#------------------------------------------------------------------
# 2단계 : 구조 계획 (개념 파일은 쓰지 않고 okf.lock.json 만)
#------------------------------------------------------------------
def run_plan(ready:dict, args, options_path:str):
    title('2단계 : 구조 계획 — 문서마다 종류 · 제목 · 시행일 · 주제 · 나눌 단위를 정함')
    command = [ready['okfb'], 'plan', *args.src, '--out', args.out, '--options', options_path, '--call', call_json(args)]
    report, code = run_with_progress(command)
    if code != 0:
        fail('계획 실패 (위 오류 글을 보세요)')
    print('')
    print(f'  {"정한 곳":6} {"종류":12} {"나눈 단위":16} {"단위 수":>6}  {"주제":10} 문서 (시행일)')
    print('  ' + '-' * 90)
    for document in report.get('documents', []):
        source = {'llm': 'LLM', 'rule': '규칙', 'lock': '잠금', 'override': '사람'}.get(document['plan_source'], document['plan_source'])
        line = (f'  {source:6} {document["kind"]:12} {document["unit_marker"]:16} {document["units"]:>6}  '
                f'{document["domain"] or "-":10} {document["title"]} ({document["effective_date"] or "날짜 없음"})')
        print(line)
        for warning in document.get('warnings', []):
            print(f'  {"":6} ↳ {warning[:110]}')
    for skipped in report.get('skipped', []):
        warn(f'같은 판이라 건너뜀: {skipped["source"]}')
    for failed in report.get('failed', []):
        warn(f'파싱 실패: {failed["source"]} — {failed["error"][:100]}')
    print('')
    ok(f'LLM 호출 {report.get("llm_calls", 0)}번 · {report.get("elapsed_sec", 0)}초 · 계획은 {os.path.join(args.out, "okf.lock.json")}')


#------------------------------------------------------------------
# 3단계 : 만들기
#------------------------------------------------------------------
def run_build(ready:dict, args, options_path:str)->dict:
    title('3단계 : 위키 만들기 — 원문 그대로 조항 · 절 개념 + LLM 요약 개념(인용 검사 통과한 것만)')
    command = [ready['okfb'], 'build', *args.src, '--out', args.out, '--options', options_path, '--call', call_json(args)]
    report, code = run_with_progress(command)
    if code == 1 or not report:
        fail('만들기 실패 (위 오류 글을 보세요)')
    counts = report['counts']
    summary = report.get('summary', {})
    print('')
    ok(f'문서 {counts["documents"]}개 → 구조 개념 {counts["structure_concepts"]}개 + 요약 개념 {counts["summary_concepts"]}개')
    ok(f'파일 : 새로 {counts["added"]} · 바뀜 {counts["updated"]} · 그대로 {counts["unchanged"]} · 지움 {counts["removed"]}')
    if summary:
        ok(f'요약 주장 : 남김 {summary.get("claims_kept", 0)} · 버림 {summary.get("claims_dropped", 0)} '
           f'(버린 이유 {summary.get("drop_reasons", {})})')
        # [bong][2026-12-10] calls 는 캐시에서 꺼낸 것까지 센 수 → 실제로 LLM 을 부른 수 = calls - cache_hits
        real_calls = summary.get('calls', 0) - summary.get('cache_hits', 0)
        ok(f'요약 LLM 실제 호출 {real_calls}번 · 캐시에서 꺼냄 {summary.get("cache_hits", 0)}번')
        for error in summary.get('errors', []):
            warn(f'요약 오류: {error[:120]}')
    ok(f'걸린 시간 : {report["elapsed_sec"]}')
    return report


#------------------------------------------------------------------
# 4단계 : 결과 보기 — 폴더별 개수 · 열어 볼 파일 · 검사
#------------------------------------------------------------------
def show_result(report:dict, args):
    title('4단계 : 결과 보기')
    bundle = os.path.abspath(args.out)

    # 1) 폴더마다 개념 수
    folder_counts:dict = {}
    examples:dict = {}
    for folder, folder_list, file_names in os.walk(bundle):
        folder_list[:] = [name for name in folder_list if not name.startswith('.')]  # .okf-cache 등은 뺌
        relative = os.path.relpath(folder, bundle)
        top = relative.split(os.sep)[0] if relative != '.' else '(루트)'
        for file_name in sorted(file_names):
            if not file_name.endswith('.md'):
                continue
            folder_counts[top] = folder_counts.get(top, 0) + 1
            if file_name != 'index.md':
                examples.setdefault(top, []).append(os.path.join(relative, file_name))
    print(f'  번들 : {bundle}')
    print('')
    for top in sorted(folder_counts):
        print(f'  {top:20} md {folder_counts[top]:4}개')
    print('')

    # 2) 열어 볼 파일
    print('  열어 볼 파일 (마크다운 편집기 · Obsidian · VS Code 등으로):')
    print(f'    - {os.path.join(bundle, "index.md")}   ← 번들 첫 화면 (폴더 · 주제 목록)')
    print(f'    - {os.path.join(bundle, "AGENTS.md")}  ← LLM 이 번들을 읽는 법')
    for top in sorted(examples):
        if top in ('(루트)',):
            continue
        for path in examples[top][:1]:
            print(f'    - {os.path.join(bundle, path)}')

    # 3) 요약 개념 하나 앞부분
    for summary_folder in ('benefits', 'terms', 'procedures', 'roles'):
        if summary_folder in examples:
            sample_path = os.path.join(bundle, examples[summary_folder][0])
            print('')
            print(f'  요약 개념 보기 : {sample_path}')
            with open(sample_path, encoding='utf-8') as file:
                lines = file.read().split('\n')
            for line in lines[:40]:
                print(f'    │ {line}')
            break

    # 4) 검사
    validate = report.get('validate') or {}
    print('')
    if report.get('conformant'):
        ok(f'OKF 적합성 검사 통과 (개념 {validate.get("concepts", "?")}개, 경고 {validate.get("warning_count", 0)}개)')
    else:
        warn(f'OKF 적합성 검사 실패 — 오류 {validate.get("error_count")}개: {json.dumps(validate.get("errors", [])[:3], ensure_ascii=False)[:300]}')
    print('')
    print('  다시 실행하면 바뀐 원본만 다시 만듭니다 (LLM 답 · 계획은 캐시 · 잠금 파일에 남음).')


#------------------------------------------------------------------
# 시작
#------------------------------------------------------------------
def main():
    parser = argparse.ArgumentParser(description='내 문서 폴더 → OKF 위키 번들 따라 하기')
    parser.add_argument('src', nargs='+', help='문서 폴더 (여러 개 가능)')
    parser.add_argument('--out', required=True, help='번들(위키)을 만들 폴더')
    parser.add_argument('--sdp-lib', default='', help='libstruct_docparse 경로 (또는 환경변수 OKFB_SDP_LIB)')
    parser.add_argument('--llm-url', default='', help='OpenAI 호환 chat 주소 (또는 OKFB_LLM_URL)')
    parser.add_argument('--llm-model', default='', help='모델 이름 (또는 OKFB_LLM_MODEL, 서버에 하나만 있으면 생략)')
    parser.add_argument('--domains', default='', help='주제 목록 파일 (예: domains/example.yaml)')
    parser.add_argument('--title', default='', help='번들 제목')
    parser.add_argument('--options', default='', help='옵션 JSON 파일 (주면 위 값들 대신 이것 — sdp · llm 주소는 덮어씀)')
    parser.add_argument('--files', nargs='*', default=[], help='이 글이 이름에 든 파일만 (예: --files 경조사 출장) — 처음엔 몇 개로 해 보기')
    parser.add_argument('--rule', action='store_true', help='LLM 없이 규칙으로만')
    parser.add_argument('--skip-plan', action='store_true', help='2단계(계획 미리 보기)를 건너뜀')
    # [bong][2026-12-10] 처음 구축할 때 설정 맞추기용
    parser.add_argument('--plan-only', action='store_true', help='2단계(계획)까지만 — 종류 · 주제가 문서에 맞는지 먼저 볼 때')
    parser.add_argument('--kinds', default='', help="종류 표 : 'default' 또는 YAML 경로 (예: kinds/회사.yaml)")
    parser.add_argument('--replan', nargs='*', default=[], help="이 글이 이름에 든 문서는 잠긴 계획을 버리고 LLM 에 다시 물음 ('*' = 전부)")
    args = parser.parse_args()

    ready = check_ready(args)

    # 쓸 옵션을 번들 캐시 폴더에 남김 (나중에 okfb 를 직접 부를 때 그대로 쓰면 됨)
    options_dir = os.path.join(args.out, '.okf-cache')
    os.makedirs(options_dir, exist_ok=True)
    options_path = os.path.join(options_dir, 'try_wiki.options.json')
    with open(options_path, 'w', encoding='utf-8') as file:
        json.dump(ready['options'], file, ensure_ascii=False, indent=1)
    ok(f'이번에 쓴 옵션 : {options_path}')

    if not args.skip_plan:
        run_plan(ready, args, options_path)
    #==============================================================
    # [bong][2026-12-10] --plan-only : 계획 표만 보고 끝 (설정을 고친 뒤 다시)
    #==============================================================
    if args.plan_only:
        print('')
        print('  계획까지만 했습니다. 종류 · 주제가 맞지 않으면 kinds · domains 파일을 고치고')
        print("  --replan '*' 를 붙여 다시 계획하세요 (doc/시험방법.md 4장).")
        return
    #==============================================================
    report = run_build(ready, args, options_path)
    show_result(report, args)


if __name__ == '__main__':
    main()
