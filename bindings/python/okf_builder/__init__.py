#----------------------------------------------------------------------
# okf_builder Python 바인딩 (ctypes) — Rust DLL(libokf_builder) 을 부른다
# - 설치 : 추가 패키지 없음 (표준 라이브러리 ctypes 만)
# - DLL 위치 : 환경변수 OKFB_LIB 또는 OkfBuilder(lib_path=...)
# - 출처 : include/okf_builder.h (ABI 1)
#----------------------------------------------------------------------

#--------------------------------------------------------------------------------
# 호출 예시
# from okf_builder import OkfBuilder
# builder = OkfBuilder(options={"kinds": "default", "plan": {"mode": "llm"}})
# result = builder.build("/data/src", "/data/bundle", call={"dry_run": False},
#                        progress=lambda stage, done, total, item: print(stage, done, total, item))
# print(result["counts"])
# builder.close()
#--------------------------------------------------------------------------------

import ctypes
import json
import os

#----------------------------------------------------------------------
# 전역 변수들 선언
#----------------------------------------------------------------------
ABI_VERSION = 1  # 이 바인딩이 아는 ABI 판

# 상태 코드 (okf_builder.h 와 같게)
OKFB_OK = 0
OKFB_EINVAL = -1       # 널 포인터 · 잘못된 JSON · 모르는 옵션
OKFB_EIO = -2          # 폴더를 읽거나 쓸 수 없음
OKFB_ERUNTIME = -3     # struct_docparse 적재 실패
OKFB_ELLM = -4         # LLM 서버에 닿지 않음
OKFB_EINVALID = -5     # 번들이 적합성 검사를 통과하지 못함 (결과는 있음)
OKFB_EBUSY = -6        # 같은 번들을 다른 빌드가 쓰는 중
OKFB_ECANCELLED = -7   # 진행 콜백이 멈춤
OKFB_EPANIC = -99

# 콜백 형
LOG_FN = ctypes.CFUNCTYPE(None, ctypes.c_int32, ctypes.c_char_p, ctypes.c_void_p)
PROGRESS_FN = ctypes.CFUNCTYPE(ctypes.c_int32, ctypes.c_char_p, ctypes.c_int32, ctypes.c_int32, ctypes.c_char_p, ctypes.c_void_p)
LLM_FN = ctypes.CFUNCTYPE(ctypes.c_int32, ctypes.c_char_p, ctypes.POINTER(ctypes.c_void_p), ctypes.c_void_p)
LLM_FREE_FN = ctypes.CFUNCTYPE(None, ctypes.c_void_p, ctypes.c_void_p)

# libc malloc/free (LLM 응답 글을 호스트가 malloc 해서 넘김)
_libc = ctypes.CDLL(None) if os.name != 'nt' else ctypes.cdll.msvcrt
_libc.malloc.restype = ctypes.c_void_p
_libc.malloc.argtypes = [ctypes.c_size_t]
_libc.free.argtypes = [ctypes.c_void_p]


#######################################################################################################
# 오류
#######################################################################################################
class OkfbError(Exception):
    #------------------------------------------------------------------
    # DLL 오류 (code = 상태 코드, result = 결과 JSON 이 있으면 그 dict)
    #------------------------------------------------------------------
    def __init__(self, code:int, message:str, result:dict=None):
        super().__init__(f'[okfb {code}] {message}')
        self.code = code        # 상태 코드
        self.message = message  # 오류문
        self.result = result    # 결과 JSON (EINVALID 일 때 번들 검사 결과 등)


#######################################################################################################
# DLL 적재
#######################################################################################################
#------------------------------------------------------------------
# DLL 경로 찾기 => 인자 → OKFB_LIB → 이 파일 옆 → 저장소 target/release
#------------------------------------------------------------------
def find_library(lib_path:str='')->str:
    if lib_path:
        return lib_path
    env_path = os.environ.get('OKFB_LIB', '')
    if env_path:
        return env_path
    # 운영체제마다 파일 이름이 다름
    if os.name == 'nt':
        file_name = 'okf_builder.dll'
    elif os.uname().sysname == 'Darwin':
        file_name = 'libokf_builder.dylib'
    else:
        file_name = 'libokf_builder.so'
    here = os.path.dirname(os.path.abspath(__file__))
    candidates = [
        os.path.join(here, file_name),
        os.path.join(here, '..', '..', '..', 'target', 'release', file_name),  # 저장소 안에서 (bindings/python/okf_builder)
        os.path.join(here, '..', '..', '..', 'target', 'debug', file_name),
    ]
    for candidate in candidates:
        if os.path.isfile(candidate):
            return os.path.normpath(candidate)
    raise OkfbError(OKFB_ERUNTIME, f'{file_name} 을 찾을 수 없음 (OKFB_LIB 환경변수로 지정)')


#------------------------------------------------------------------
# DLL 열고 함수 모양 지정
#------------------------------------------------------------------
def load_library(lib_path:str=''):
    lib = ctypes.CDLL(find_library(lib_path))
    char_out = ctypes.POINTER(ctypes.c_void_p)  # char** (해제를 위해 void* 로 받음)

    lib.okfb_abi_version.restype = ctypes.c_uint32
    lib.okfb_version.restype = ctypes.c_char_p
    lib.okfb_last_error.restype = ctypes.c_char_p
    lib.okfb_free.argtypes = [ctypes.c_void_p]
    lib.okfb_open.argtypes = [ctypes.c_char_p, LOG_FN, ctypes.c_void_p, ctypes.POINTER(ctypes.c_void_p)]
    lib.okfb_open.restype = ctypes.c_int32
    lib.okfb_close.argtypes = [ctypes.c_void_p]
    lib.okfb_set_llm.argtypes = [ctypes.c_void_p, LLM_FN, LLM_FREE_FN, ctypes.c_void_p]
    lib.okfb_set_llm.restype = ctypes.c_int32
    for name in ['okfb_plan', 'okfb_build']:
        function = getattr(lib, name)
        function.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p, PROGRESS_FN, ctypes.c_void_p, char_out]
        function.restype = ctypes.c_int32
    lib.okfb_validate.argtypes = [ctypes.c_void_p, ctypes.c_char_p, char_out]
    lib.okfb_validate.restype = ctypes.c_int32
    lib.okfb_migrate.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p, char_out]
    lib.okfb_migrate.restype = ctypes.c_int32
    lib.okfb_profile.argtypes = [ctypes.c_void_p, ctypes.c_char_p, char_out]
    lib.okfb_profile.restype = ctypes.c_int32
    lib.okfb_formats.argtypes = [ctypes.c_void_p, char_out]
    lib.okfb_formats.restype = ctypes.c_int32
    # [bong][2026-12-10] 번들 읽기 (옛 DLL 에는 없으므로 있을 때만)
    if hasattr(lib, 'okfb_read_bundle'):
        lib.okfb_read_bundle.argtypes = [ctypes.c_void_p, ctypes.c_char_p, char_out]
        lib.okfb_read_bundle.restype = ctypes.c_int32
    # [bong][2026-12-16] 검사 확장 (0.1.2 부터 — 옛 DLL 에는 없으므로 있을 때만)
    if hasattr(lib, 'okfb_validate_ex'):
        lib.okfb_validate_ex.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_char_p, char_out]
        lib.okfb_validate_ex.restype = ctypes.c_int32

    # ABI 판 확인
    abi = lib.okfb_abi_version()
    if abi != ABI_VERSION:
        raise OkfbError(OKFB_ERUNTIME, f'ABI 판이 다름: DLL={abi}, 바인딩={ABI_VERSION}')
    return lib


#######################################################################################################
# 빌더
#######################################################################################################
class OkfBuilder:
    #------------------------------------------------------------------
    # 핸들 열기
    # -in : options = 옵션 dict (설계서 3.3), lib_path = DLL 경로 (없으면 OKFB_LIB)
    # -option : log = 로그 함수 (level:int, msg:str) (default=None)
    # -option : llm = 호스트 LLM 함수 (request:dict)->dict (OpenAI chat 응답) — 주면 HTTP 대신 이것 (default=None)
    #------------------------------------------------------------------
    def __init__(self, options:dict=None, lib_path:str='', log=None, llm=None):
        self.lib = load_library(lib_path)
        self.handle = ctypes.c_void_p()
        self._log_callback = LOG_FN(self._make_log(log))  # 콜백 객체는 붙잡아 둬야 GC 되지 않음
        self._llm_callbacks = None

        options_text = json.dumps(options or {}, ensure_ascii=False).encode('utf-8')
        code = self.lib.okfb_open(options_text, self._log_callback, None, ctypes.byref(self.handle))
        self._check(code)
        if llm is not None:
            self.set_llm(llm)

    #------------------------------------------------------------------
    # 로그 콜백 감싸기
    #------------------------------------------------------------------
    @staticmethod
    def _make_log(log):
        def callback(level, message, user):
            if log is not None:
                log(int(level), message.decode('utf-8', 'replace'))
        return callback

    #------------------------------------------------------------------
    # 상태 코드 확인 → 실패면 OkfbError
    #------------------------------------------------------------------
    def _check(self, code:int, result:dict=None):
        if code == OKFB_OK:
            return
        raw_error = self.lib.okfb_last_error() or b''
        raise OkfbError(code, raw_error.decode('utf-8', 'replace'), result)

    #------------------------------------------------------------------
    # DLL 이 준 char* → dict (그리고 해제)
    #------------------------------------------------------------------
    def _take_json(self, pointer:ctypes.c_void_p)->dict:
        if not pointer.value:
            return {}
        text = ctypes.string_at(pointer.value).decode('utf-8')
        self.lib.okfb_free(pointer)
        return json.loads(text)

    #------------------------------------------------------------------
    # 호스트 LLM 걸기 (None 이면 HTTP 로 되돌림)
    # -in : llm = 함수(request:dict)->dict  => request 는 OpenAI chat 요청, 답은 OpenAI chat 응답
    #------------------------------------------------------------------
    def set_llm(self, llm):
        if llm is None:
            self._llm_callbacks = None
            self._check(self.lib.okfb_set_llm(self.handle, LLM_FN(), LLM_FREE_FN(), None))
            return

        def call(request_text, out_pointer, user):
            try:
                request = json.loads(request_text.decode('utf-8'))
                response = llm(request)
                if isinstance(response, str):
                    response_text = response
                else:
                    response_text = json.dumps(response, ensure_ascii=False)
                encoded = response_text.encode('utf-8') + b'\0'
                buffer = _libc.malloc(len(encoded))       # DLL 이 release 콜백으로 돌려줌
                ctypes.memmove(buffer, encoded, len(encoded))
                out_pointer[0] = buffer
                return 0
            except Exception as e:
                print(f'[error]okf_builder.llm=>{e}')
                return 1

        def release(pointer, user):
            _libc.free(pointer)

        self._llm_callbacks = (LLM_FN(call), LLM_FREE_FN(release))  # GC 되지 않게 붙잡음
        self._check(self.lib.okfb_set_llm(self.handle, self._llm_callbacks[0], self._llm_callbacks[1], None))

    #------------------------------------------------------------------
    # 계획 · 빌드 공통
    #------------------------------------------------------------------
    def _run(self, function, src_dir, bundle_dir:str, call:dict, progress)->dict:
        # 원본 폴더 — 하나면 그대로, 여럿이면 JSON 배열 글
        if isinstance(src_dir, (list, tuple)):
            src_text = json.dumps(list(src_dir), ensure_ascii=False)
        else:
            src_text = str(src_dir)

        def progress_callback(stage, done, total, item, user):
            if progress is None:
                return 0
            keep_going = progress(stage.decode('utf-8'), int(done), int(total), item.decode('utf-8'))
            if keep_going is False:
                return 1  # 멈춤
            return 0

        callback = PROGRESS_FN(progress_callback)
        out_pointer = ctypes.c_void_p()
        code = function(self.handle, src_text.encode('utf-8'), str(bundle_dir).encode('utf-8'),
                        json.dumps(call or {}, ensure_ascii=False).encode('utf-8'), callback, None, ctypes.byref(out_pointer))
        result = self._take_json(out_pointer)
        self._check(code, result)
        return result

    #------------------------------------------------------------------
    # 계획만 (번들은 쓰지 않음)
    # -in : src_dir = '/data/src' 또는 ['/a', '/b'], bundle_dir = '/data/bundle'
    # -option : call = 호출 옵션 dict, progress = 함수(stage, done, total, item) → False 면 멈춤
    # -out: dict = 문서별 종류 · 제목 · 단위 · 경고
    #------------------------------------------------------------------
    def plan(self, src_dir, bundle_dir:str, call:dict=None, progress=None)->dict:
        return self._run(self.lib.okfb_plan, src_dir, bundle_dir, call, progress)

    #------------------------------------------------------------------
    # 만들기 (없으면 새로, 있으면 증분)
    # -out: dict = 결과 JSON (counts · documents · validate · git …)
    #------------------------------------------------------------------
    def build(self, src_dir, bundle_dir:str, call:dict=None, progress=None)->dict:
        return self._run(self.lib.okfb_build, src_dir, bundle_dir, call, progress)

    #------------------------------------------------------------------
    # 검사 => 부적합이면 OkfbError(EINVALID) 의 result 에 보고서
    #------------------------------------------------------------------
    def validate(self, bundle_dir:str)->dict:
        out_pointer = ctypes.c_void_p()
        code = self.lib.okfb_validate(self.handle, str(bundle_dir).encode('utf-8'), ctypes.byref(out_pointer))
        result = self._take_json(out_pointer)
        self._check(code, result)
        return result

    #------------------------------------------------------------------
    # [bong][2026-12-16] 검사 확장 (DLL 함수 okfb_validate_ex, 0.1.2 부터)
    # -in : bundle_dir = 번들 루트 폴더 경로
    # -option : all_warnings = True 면 경고를 200개에서 자르지 않음 (default=False)
    # -option : errorbook = 오류장부 경로 ('…/.okf-lint/errorbook.yaml', '' 이면 안 씀)
    # -option : status_trust_mismatch = stable 인데 verified 없음 규칙 켜기 (default=False)
    # -out: dict = 검사 결과 (항목마다 issue_id · target · suggestion, 장부를 쓰면 status · errorbook)
    #       부적합이면 OkfbError(EINVALID) 의 result 에 보고서
    #------------------------------------------------------------------
    def validate_ex(self, bundle_dir:str, all_warnings:bool=False, errorbook:str='', status_trust_mismatch:bool=False)->dict:
        if not hasattr(self.lib, 'okfb_validate_ex'):
            raise OkfbError(OKFB_ERUNTIME, 'DLL 에 okfb_validate_ex 가 없음 (0.1.2 이상으로 다시 빌드)')
        options = {'all_warnings': all_warnings, 'errorbook': str(errorbook or ''),
                   'rules': {'status_trust_mismatch': status_trust_mismatch}}
        out_pointer = ctypes.c_void_p()
        code = self.lib.okfb_validate_ex(self.handle, str(bundle_dir).encode('utf-8'),
                                         json.dumps(options, ensure_ascii=False).encode('utf-8'), ctypes.byref(out_pointer))
        result = self._take_json(out_pointer)
        self._check(code, result)
        return result

    #------------------------------------------------------------------
    # 판 옮기기 (원본 파싱 · LLM 없이)
    #------------------------------------------------------------------
    def migrate(self, bundle_dir:str, to_okf_version:str, call:dict=None)->dict:
        out_pointer = ctypes.c_void_p()
        code = self.lib.okfb_migrate(self.handle, str(bundle_dir).encode('utf-8'), to_okf_version.encode('utf-8'),
                                     json.dumps(call or {}).encode('utf-8'), ctypes.byref(out_pointer))
        result = self._take_json(out_pointer)
        self._check(code, result)
        return result

    #------------------------------------------------------------------
    # 문서 하나의 요약표
    #------------------------------------------------------------------
    def profile(self, file_path:str)->dict:
        out_pointer = ctypes.c_void_p()
        code = self.lib.okfb_profile(self.handle, str(file_path).encode('utf-8'), ctypes.byref(out_pointer))
        result = self._take_json(out_pointer)
        self._check(code, result)
        return result

    #------------------------------------------------------------------
    # 번들 읽기 (DLL 함수 okfb_read_bundle 호출)
    #=> 번들 폴더의 개념 파일들을 DLL 이 읽어서 JSON 으로 돌려준다.
    #    호스트(Python)가 OKF 앞머리 · 링크 해석 코드를 따로 갖지 않아도 된다.
    #    1) DLL 에 폴더 경로를 넘겨 JSON 글을 받음
    #    2) dict 로 바꾸고 DLL 메모리는 okfb_free 로 해제
    #
    # -in: bundle_dir = 번들 루트 폴더 경로
    #
    # -out: result = {"root", "okf_version", "metadata", "concepts":[…], "non_concepts", "parse_errors"}
    # -out: error = 폴더가 없으면 OkfbError(EIO), DLL 이 옛 판이라 함수가 없으면 OkfbError(ERUNTIME)
    #------------------------------------------------------------------
    def read_bundle(self, bundle_dir:str)->dict:
        # 옛 DLL 은 이 함수가 없으므로 분명한 오류로 알린다
        if not hasattr(self.lib, 'okfb_read_bundle'):
            raise OkfbError(OKFB_ERUNTIME, 'DLL 에 okfb_read_bundle 이 없음 (0.1.1 이상으로 다시 빌드)')
        out_pointer = ctypes.c_void_p()
        code = self.lib.okfb_read_bundle(self.handle, str(bundle_dir).encode('utf-8'), ctypes.byref(out_pointer))
        result = self._take_json(out_pointer)
        self._check(code, result)
        return result

    #------------------------------------------------------------------
    # 쓸 수 있는 OKF 판
    #------------------------------------------------------------------
    def formats(self)->dict:
        out_pointer = ctypes.c_void_p()
        code = self.lib.okfb_formats(self.handle, ctypes.byref(out_pointer))
        result = self._take_json(out_pointer)
        self._check(code, result)
        return result

    #------------------------------------------------------------------
    # DLL 판 글
    #------------------------------------------------------------------
    def version(self)->str:
        return self.lib.okfb_version().decode('utf-8')

    #------------------------------------------------------------------
    # 핸들 닫기 (두 번 불러도 됨)
    #------------------------------------------------------------------
    def close(self):
        if self.handle and self.handle.value:
            self.lib.okfb_close(self.handle)
            self.handle = ctypes.c_void_p()

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.close()

    def __del__(self):
        try:
            self.close()
        except Exception:
            pass
