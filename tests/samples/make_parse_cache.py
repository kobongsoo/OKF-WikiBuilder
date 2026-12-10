#----------------------------------------------------------------------
# 시험 자료의 파싱 결과(JSON) 만들기 — sdp 없이 CLI 시험을 돌리려고
# - 설치 : 추가 패키지 없음
# - 실행 : python3 tests/samples/make_parse_cache.py   (src/*.txt 를 고치면 다시 돌린다)
# - 출력 : tests/samples/parse/<원본 sha256>.json  (okfb 의 '.okf-cache/parse' 캐시와 같은 꼴)
# - 원본 글의 표시 : '# ' = 수준 1 제목, '## ' = 수준 2 제목, 나머지 줄 = 문단
#   => 진짜 sdp 로 .txt 를 파싱하면 결과가 다르다. 이 파일은 시험용 가짜 파싱 결과다.
#----------------------------------------------------------------------
import hashlib
import json
import os
import unicodedata

HERE = os.path.dirname(os.path.abspath(__file__))
SRC_DIR = os.path.join(HERE, 'src')        # 시험 원본
OUT_DIR = os.path.join(HERE, 'parse')      # 가짜 파싱 결과


#------------------------------------------------------------------
# 글 한 줄 → 블록 하나
# -in : line = '## 제1조(목적)'
# -out: dict = {'type': 'heading', 'level': 2, 'text': '제1조(목적)', 'page': 1}
#------------------------------------------------------------------
def line_to_block(line:str)->dict:
    if line.startswith('## '):
        return {'type': 'heading', 'level': 2, 'text': line[3:].strip(), 'page': 1}
    if line.startswith('# '):
        return {'type': 'heading', 'level': 1, 'text': line[2:].strip(), 'page': 1}
    return {'type': 'paragraph', 'text': line.strip(), 'page': 1}


#------------------------------------------------------------------
# 원본 하나 → 파싱 결과 JSON 파일
#------------------------------------------------------------------
def make_one(path:str):
    raw = open(path, 'rb').read()
    sha256 = hashlib.sha256(raw).hexdigest()  # okfb 가 캐시 이름으로 쓰는 값

    # 1) 줄 → 블록 (빈 줄은 버림)
    blocks:list = []
    for line in raw.decode('utf-8').splitlines():
        if line.strip():
            blocks.append(line_to_block(line))

    # 2) sdp 결과와 같은 머리 정보
    file_name = unicodedata.normalize('NFC', os.path.basename(path))
    result = {
        'schema': 1, 'blocks_version': 11, 'parser': 'struct_docparse 0.7.0 (시험용 가짜)',
        'format': 'txt', 'title': os.path.splitext(file_name)[0], 'pages': 1, 'warnings': [],
        'blocks': blocks, 'parser_version': '0.7.0',
    }
    out_path = os.path.join(OUT_DIR, f'{sha256}.json')
    with open(out_path, 'w', encoding='utf-8') as out:
        json.dump(result, out, ensure_ascii=False, indent=1)
    print(f'*{file_name} → parse/{sha256[:12]}….json ({len(blocks)} 블록)')


if __name__ == '__main__':
    os.makedirs(OUT_DIR, exist_ok=True)
    # 예전 결과는 지우고 새로 (원본을 고치면 sha 가 바뀜)
    for old_name in os.listdir(OUT_DIR):
        os.remove(os.path.join(OUT_DIR, old_name))
    for folder, _, file_names in sorted(os.walk(SRC_DIR)):
        for file_name in sorted(file_names):
            if file_name.endswith('.txt'):
                make_one(os.path.join(folder, file_name))
