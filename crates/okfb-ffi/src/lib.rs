//----------------------------------------------------------------------
// okf_builder C ABI (ABI 1) — 설계서 3장
// - 문자열은 모두 UTF-8 · NUL 끝. DLL 이 돌려준 char* 는 okfb_free 로 돌려줌 (okfb_version · okfb_last_error 는 빼고)
// - 반환값 = 상태 코드 (OKFB_OK = 0), 결과는 out 포인터
// - 안쪽 panic 은 잡아서 OKFB_EPANIC (프로세스는 살아 있음)
// - 핸들 하나는 한 번에 빌드 하나 · 같은 번들 폴더 동시 빌드는 잠금 파일로 막음 (OKFB_EBUSY)
// - 빌드 : cargo build --release -p okfb-ffi  → target/release/libokf_builder.{dylib,so} · okf_builder.dll
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시 (C)
// OkfbHandle* h = NULL;
// okfb_open("{\"kinds\":\"default\"}", NULL, NULL, &h);
// char* out = NULL;
// int32_t rc = okfb_build(h, "/data/src", "/data/bundle", "{}", NULL, NULL, &out);
// if (rc != OKFB_OK) printf("%s\n", okfb_last_error());
// okfb_free(out); okfb_close(h);
//--------------------------------------------------------------------------------

use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use okfb_core::build::Builder;
use okfb_core::format::FormatProfile;
use okfb_core::llm::{CallbackLlm, LlmBackend};
use okfb_core::migrate::{migrate_bundle, profile_for_bundle};
use okfb_core::options::{CallOptions, Options};
use okfb_core::validate::validate_bundle;
use okfb_core::errorbook::{lint_bundle, LintOptions}; // [bong][2026-12-16] okfb_validate_ex (AR-002)
use serde_json::{json, Value};

//----------------------------------------------------------------------
// 상태 코드 (include/okf_builder.h 와 같게)
//----------------------------------------------------------------------
pub const OKFB_OK: i32 = 0;
pub const OKFB_EINVAL: i32 = -1; // 널 포인터 · 잘못된 JSON · 모르는 옵션
pub const OKFB_EIO: i32 = -2; // 폴더를 읽거나 쓸 수 없음
pub const OKFB_ERUNTIME: i32 = -3; // struct_docparse 적재 실패 · 판이 낮음
pub const OKFB_ELLM: i32 = -4; // LLM 서버에 닿지 않음 (llm.required=true 일 때만)
pub const OKFB_EINVALID: i32 = -5; // 번들이 적합성 검사를 통과하지 못함 (파일은 씀)
pub const OKFB_EBUSY: i32 = -6; // 같은 번들을 다른 빌드가 쓰는 중
pub const OKFB_ECANCELLED: i32 = -7; // 진행 콜백이 멈추라고 함
pub const OKFB_EPANIC: i32 = -99;

pub const ABI_VERSION: u32 = 1;
const BUSY_FILE_NAME: &str = ".okf-build.lock"; // 번들 폴더 안 동시 빌드 막기 파일

//----------------------------------------------------------------------
// 콜백 형
//----------------------------------------------------------------------
pub type OkfbLogFn = Option<unsafe extern "C" fn(level: i32, msg: *const c_char, user: *mut c_void)>;
pub type OkfbProgressFn =
    Option<unsafe extern "C" fn(stage: *const c_char, done: i32, total: i32, item: *const c_char, user: *mut c_void) -> i32>;
pub type OkfbLlmFn = Option<unsafe extern "C" fn(request_json: *const c_char, out_response_json: *mut *mut c_char, user: *mut c_void) -> i32>;
pub type OkfbLlmFreeFn = Option<unsafe extern "C" fn(p: *mut c_char, user: *mut c_void)>;

//------------------------------------------------------------------
// 호스트 LLM 콜백 묶음 (스레드를 넘겨도 되는지는 호스트 책임 → Send 로 표시)
//------------------------------------------------------------------
#[derive(Clone, Copy)]
struct HostLlm {
    call: unsafe extern "C" fn(*const c_char, *mut *mut c_char, *mut c_void) -> i32,
    release: OkfbLlmFreeFn,
    user: *mut c_void,
}
unsafe impl Send for HostLlm {}

//------------------------------------------------------------------
// 핸들 (C 에는 불투명)
//------------------------------------------------------------------
pub struct OkfbHandle {
    builder: Builder,                // 옵션 · 형식 프로필 · 종류 표
    options: Options,                // 판 옮기기 등에서 다시 씀
    log: OkfbLogFn,                  // 로그 콜백
    log_user: *mut c_void,           // 로그 콜백 user
    llm: Mutex<Option<HostLlm>>,     // 호스트 LLM (없으면 HTTP)
    running: Mutex<()>,              // 한 번에 빌드 하나
}

//----------------------------------------------------------------------
// 스레드마다 마지막 오류문
//----------------------------------------------------------------------
thread_local! {
    static LAST_ERROR: RefCell<CString> = RefCell::new(CString::new("").unwrap());
}
static VERSION_TEXT: once_cell_lite::Lazy = once_cell_lite::Lazy::new();

//------------------------------------------------------------------
// 오류문 남기기 (NUL 이 들어 있으면 빼고)
//------------------------------------------------------------------
fn set_error(message: &str) {
    let cleaned = message.replace('\0', " ");
    LAST_ERROR.with(|slot| {
        *slot.borrow_mut() = CString::new(cleaned).unwrap_or_default();
    });
}

//------------------------------------------------------------------
// core 오류문 → 상태 코드
//------------------------------------------------------------------
fn code_of(message: &str) -> i32 {
    if message == "cancelled" {
        return OKFB_ECANCELLED;
    }
    let is_llm = message.contains("LLM 오류");
    let is_runtime = message.contains("struct_docparse") || message.contains("sdp") || message.contains("파서");
    let is_invalid = message.contains("형식 프로필") || message.contains("옵션") || message.contains("JSON") || message.contains("모르는") || message.contains("plan.mode");
    let is_io = message.contains("읽을 수 없") || message.contains("쓸 수 없") || message.contains("폴더") || message.contains("원본 파일");
    if is_llm {
        return OKFB_ELLM;
    }
    if is_runtime {
        return OKFB_ERUNTIME;
    }
    if is_invalid {
        return OKFB_EINVAL;
    }
    if is_io {
        return OKFB_EIO;
    }
    OKFB_EIO
}

//------------------------------------------------------------------
// C 문자열 → Rust (널이면 기본값, UTF-8 이 아니면 오류)
//------------------------------------------------------------------
unsafe fn read_str(pointer: *const c_char, default: &str) -> Result<String, String> {
    if pointer.is_null() {
        return Ok(default.to_string());
    }
    match CStr::from_ptr(pointer).to_str() {
        Ok(text) => Ok(text.to_string()),
        Err(_) => Err("문자열이 UTF-8 이 아님".to_string()),
    }
}

//------------------------------------------------------------------
// 결과 JSON → 새 char* (okfb_free 로 돌려받음)
//------------------------------------------------------------------
unsafe fn put_json(out: *mut *mut c_char, value: &Value) {
    if out.is_null() {
        return;
    }
    let text = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string());
    *out = CString::new(text.replace('\0', " ")).unwrap_or_default().into_raw();
}

//------------------------------------------------------------------
// panic 을 잡아 상태 코드로 (안쪽 함수는 Result<i32, String>)
//------------------------------------------------------------------
fn guard<F: FnOnce() -> Result<i32, String>>(body: F) -> i32 {
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(Ok(code)) => {
            if code == OKFB_OK {
                set_error("");
            }
            code
        }
        Ok(Err(message)) => {
            let code = code_of(&message);
            set_error(&message);
            code
        }
        Err(payload) => {
            let detail = if let Some(text) = payload.downcast_ref::<&str>() {
                text.to_string()
            } else if let Some(text) = payload.downcast_ref::<String>() {
                text.clone()
            } else {
                "알 수 없는 panic".to_string()
            };
            set_error(&format!("panic: {}", detail));
            OKFB_EPANIC
        }
    }
}

//------------------------------------------------------------------
// 원본 폴더 인자 — 경로 하나, 또는 JSON 배열 글 '["/a","/b"]' (여러 폴더)
//------------------------------------------------------------------
fn source_dirs_of(text: &str) -> Result<Vec<PathBuf>, String> {
    let trimmed = text.trim();
    if trimmed.starts_with('[') {
        let list: Vec<String> = serde_json::from_str(trimmed).map_err(|error| format!("src_dir JSON 배열 오류: {}", error))?;
        return Ok(list.into_iter().map(PathBuf::from).collect());
    }
    if trimmed.is_empty() {
        return Err("src_dir 이 비어 있음".to_string());
    }
    Ok(vec![PathBuf::from(trimmed)])
}

//------------------------------------------------------------------
// 같은 번들 폴더 동시 빌드 막기 — 파일을 새로 만들 수 있을 때만 진행, 끝나면 지움
//------------------------------------------------------------------
struct BusyGuard {
    path: PathBuf,
}

impl BusyGuard {
    fn acquire(bundle_dir: &Path) -> Result<BusyGuard, i32> {
        if std::fs::create_dir_all(bundle_dir).is_err() {
            set_error(&format!("번들 폴더를 만들 수 없음: {}", bundle_dir.display()));
            return Err(OKFB_EIO);
        }
        let path = bundle_dir.join(BUSY_FILE_NAME);
        let opened = std::fs::OpenOptions::new().write(true).create_new(true).open(&path);
        match opened {
            Ok(_) => Ok(BusyGuard { path }),
            Err(_) => {
                set_error(&format!("다른 빌드가 이 번들을 쓰는 중: {} (멈춘 빌드라면 이 파일을 지우세요)", path.display()));
                Err(OKFB_EBUSY)
            }
        }
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

//------------------------------------------------------------------
// 호스트 LLM 콜백 → core 의 LlmBackend
// => 응답은 OpenAI chat 응답 JSON (choices[0].message.content), 그냥 글이면 그 글을 답으로
//------------------------------------------------------------------
fn host_backend(host: HostLlm, model: &str, llm_options: &okfb_core::options::LlmOptions) -> CallbackLlm {
    let call = move |request: &Value| -> Result<String, String> {
        let host: HostLlm = host; // 묶음 통째로 옮김 (필드만 따로 잡으면 Send 가 안 됨)
        let request_text = CString::new(request.to_string().replace('\0', " ")).unwrap_or_default();
        let mut response_pointer: *mut c_char = std::ptr::null_mut();
        let code = unsafe { (host.call)(request_text.as_ptr(), &mut response_pointer, host.user) };
        if code != 0 || response_pointer.is_null() {
            return Err(format!("호스트 LLM 콜백이 실패함 (코드 {})", code));
        }
        let response_text = unsafe { CStr::from_ptr(response_pointer).to_string_lossy().to_string() };
        if let Some(release) = host.release {
            unsafe { release(response_pointer, host.user) }; // 호스트가 malloc 한 것 → 호스트가 해제
        }
        match serde_json::from_str::<Value>(&response_text) {
            Ok(response) => match response.pointer("/choices/0/message/content").and_then(|value| value.as_str()) {
                Some(content) => Ok(content.to_string()),
                None => Err(format!("호스트 LLM 응답에 choices[0].message.content 가 없음: {}", response_text.chars().take(200).collect::<String>())),
            },
            Err(_) => Ok(response_text),
        }
    };
    CallbackLlm { model: model.to_string(), options: llm_options.clone(), call: Box::new(call) }
}

//------------------------------------------------------------------
// 진행 이벤트 → C 콜백 (0 이 아니면 멈춤) + 로그 콜백
//------------------------------------------------------------------
fn make_progress<'a>(progress: OkfbProgressFn, user: *mut c_void) -> impl FnMut(&Value) -> bool + 'a {
    move |event: &Value| -> bool {
        let callback = match progress {
            Some(callback) => callback,
            None => return true,
        };
        let stage = CString::new(event["stage"].as_str().unwrap_or("").replace('\0', " ")).unwrap_or_default();
        let item = CString::new(event["file"].as_str().unwrap_or("").replace('\0', " ")).unwrap_or_default();
        let done = event["done"].as_i64().unwrap_or(0) as i32;
        let total = event["total"].as_i64().unwrap_or(0) as i32;
        let answer = unsafe { callback(stage.as_ptr(), done, total, item.as_ptr(), user) };
        answer == 0
    }
}

impl OkfbHandle {
    //------------------------------------------------------------------
    // 로그 콜백 부르기 (level 0=정보, 1=경고, 2=오류)
    //------------------------------------------------------------------
    fn log(&self, level: i32, message: &str) {
        if let Some(callback) = self.log {
            let text = CString::new(message.replace('\0', " ")).unwrap_or_default();
            unsafe { callback(level, text.as_ptr(), self.log_user) };
        }
    }

    //------------------------------------------------------------------
    // 계획 · 빌드 공통 (한 번에 하나 · 번들 잠금 · LLM 고르기)
    // -in : build = true 면 빌드, false 면 계획만
    //------------------------------------------------------------------
    fn run(&self, build: bool, src_dir: &str, bundle_dir: &str, call_json: &str, progress: OkfbProgressFn, user: *mut c_void) -> Result<(i32, Value), String> {
        // 1) 한 번에 하나
        let _running = match self.running.try_lock() {
            Ok(lock) => lock,
            Err(_) => return Ok((OKFB_EBUSY, json!({"ok": false, "error": "이 핸들은 다른 작업 중"}))),
        };
        // 2) 인자
        let src_dirs = source_dirs_of(src_dir)?;
        let bundle_path = PathBuf::from(bundle_dir);
        let call = CallOptions::from_json(if call_json.trim().is_empty() { "{}" } else { call_json })?;
        // 3) 번들 잠금 (빌드 · 계획 모두 캐시 · 잠금 파일을 씀)
        let _busy = match BusyGuard::acquire(&bundle_path) {
            Ok(guard) => guard,
            Err(code) => return Ok((code, json!({"ok": false}))),
        };
        // 4) LLM (호스트 콜백이 있으면 그것)
        let host = *self.llm.lock().map_err(|_| "LLM 잠금 오류".to_string())?;
        let model_name = if self.options.llm.model.is_empty() { "host".to_string() } else { self.options.llm.model.clone() };
        let mut host_llm = host.map(|host| host_backend(host, &model_name, &self.options.llm));
        let backend: Option<&mut dyn LlmBackend> = match host_llm.as_mut() {
            Some(llm) => Some(llm),
            None => None,
        };
        // 5) 실행
        let mut progress_fn = make_progress(progress, user);
        self.log(0, &format!("{} 시작: {} → {}", if build { "build" } else { "plan" }, src_dir, bundle_dir));
        let result = if build {
            self.builder.build(&src_dirs, &bundle_path, &call, backend, &mut progress_fn)?
        } else {
            self.builder.plan(&src_dirs, &bundle_path, &call, backend, &mut progress_fn)?
        };
        // 6) 검사 실패는 파일을 쓴 뒤 EINVALID
        let is_conformant = result.get("conformant").and_then(|value| value.as_bool()).unwrap_or(true);
        if build && !is_conformant {
            set_error("번들이 OKF 적합성 검사를 통과하지 못함 (결과 JSON 의 validate 참고)");
            return Ok((OKFB_EINVALID, result));
        }
        Ok((OKFB_OK, result))
    }
}

//######################################################################################################
// 내보내는 함수
//######################################################################################################

//------------------------------------------------------------------
// ABI 판 (1)
//------------------------------------------------------------------
#[no_mangle]
pub extern "C" fn okfb_abi_version() -> u32 {
    ABI_VERSION
}

//------------------------------------------------------------------
// 판 글 — "0.1.0 okf=0.3 sdp>=0.7.0 prompts=p1" (해제하지 않음)
//------------------------------------------------------------------
#[no_mangle]
pub extern "C" fn okfb_version() -> *const c_char {
    VERSION_TEXT.get().as_ptr()
}

//------------------------------------------------------------------
// 이 스레드의 마지막 오류문 (해제하지 않음, 다음 호출까지 유효)
//------------------------------------------------------------------
#[no_mangle]
pub extern "C" fn okfb_last_error() -> *const c_char {
    LAST_ERROR.with(|slot| slot.borrow().as_ptr())
}

//------------------------------------------------------------------
// DLL 이 돌려준 char* 해제
//------------------------------------------------------------------
#[no_mangle]
pub unsafe extern "C" fn okfb_free(pointer: *mut c_char) {
    if pointer.is_null() {
        return;
    }
    drop(CString::from_raw(pointer));
}

//------------------------------------------------------------------
// 핸들 열기
// -in : options_json = 옵션 JSON (널이면 '{}'), log · user = 로그 콜백 (널 가능)
// -out: *out = 핸들
//------------------------------------------------------------------
#[no_mangle]
pub unsafe extern "C" fn okfb_open(options_json: *const c_char, log: OkfbLogFn, user: *mut c_void, out: *mut *mut OkfbHandle) -> i32 {
    guard(|| {
        if out.is_null() {
            set_error("out 이 널");
            return Ok(OKFB_EINVAL);
        }
        let text = read_str(options_json, "{}")?;
        let options = match Options::from_json(&text) {
            Ok(options) => options,
            Err(error) => {
                set_error(&error);
                return Ok(OKFB_EINVAL);
            }
        };
        let builder = match Builder::open(&options) {
            Ok(builder) => builder,
            Err(error) => {
                set_error(&error);
                return Ok(OKFB_EINVAL);
            }
        };
        let handle = OkfbHandle { builder, options, log, log_user: user, llm: Mutex::new(None), running: Mutex::new(()) };
        *out = Box::into_raw(Box::new(handle));
        Ok(OKFB_OK)
    })
}

//------------------------------------------------------------------
// 핸들 닫기 (널이면 아무것도 안 함)
//------------------------------------------------------------------
#[no_mangle]
pub unsafe extern "C" fn okfb_close(handle: *mut OkfbHandle) {
    if handle.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| drop(Box::from_raw(handle))));
}

//------------------------------------------------------------------
// 호스트 LLM 콜백 걸기 (call 이 널이면 옵션의 HTTP 로 되돌림)
//------------------------------------------------------------------
#[no_mangle]
pub unsafe extern "C" fn okfb_set_llm(handle: *mut OkfbHandle, call: OkfbLlmFn, release: OkfbLlmFreeFn, user: *mut c_void) -> i32 {
    guard(|| {
        let handle = match handle.as_ref() {
            Some(handle) => handle,
            None => {
                set_error("핸들이 널");
                return Ok(OKFB_EINVAL);
            }
        };
        let mut slot = handle.llm.lock().map_err(|_| "LLM 잠금 오류".to_string())?;
        *slot = call.map(|call| HostLlm { call, release, user });
        Ok(OKFB_OK)
    })
}

//------------------------------------------------------------------
// 계획 · 빌드 공통 진입
//------------------------------------------------------------------
#[allow(clippy::too_many_arguments)]
unsafe fn run_entry(
    build: bool,
    handle: *mut OkfbHandle,
    src_dir: *const c_char,
    bundle_dir: *const c_char,
    call_opts_json: *const c_char,
    progress: OkfbProgressFn,
    user: *mut c_void,
    out_json: *mut *mut c_char,
) -> i32 {
    guard(|| {
        let handle = match handle.as_ref() {
            Some(handle) => handle,
            None => {
                set_error("핸들이 널");
                return Ok(OKFB_EINVAL);
            }
        };
        if src_dir.is_null() || bundle_dir.is_null() {
            set_error("src_dir · bundle_dir 이 널");
            return Ok(OKFB_EINVAL);
        }
        let src_text = read_str(src_dir, "")?;
        let bundle_text = read_str(bundle_dir, "")?;
        let call_text = read_str(call_opts_json, "{}")?;
        match handle.run(build, &src_text, &bundle_text, &call_text, progress, user) {
            Ok((code, result)) => {
                put_json(out_json, &result);
                Ok(code)
            }
            Err(error) => {
                handle.log(2, &error);
                put_json(out_json, &json!({"ok": false, "error": error}));
                Err(error)
            }
        }
    })
}

//------------------------------------------------------------------
// 계획만 (번들은 쓰지 않음 — 계획 캐시 · 잠금 파일만)
//------------------------------------------------------------------
#[no_mangle]
pub unsafe extern "C" fn okfb_plan(
    handle: *mut OkfbHandle,
    src_dir: *const c_char,
    bundle_dir: *const c_char,
    call_opts_json: *const c_char,
    progress: OkfbProgressFn,
    user: *mut c_void,
    out_json: *mut *mut c_char,
) -> i32 {
    run_entry(false, handle, src_dir, bundle_dir, call_opts_json, progress, user, out_json)
}

//------------------------------------------------------------------
// 만들기 (bundle_dir 이 없으면 만들고, 있으면 증분)
//------------------------------------------------------------------
#[no_mangle]
pub unsafe extern "C" fn okfb_build(
    handle: *mut OkfbHandle,
    src_dir: *const c_char,
    bundle_dir: *const c_char,
    call_opts_json: *const c_char,
    progress: OkfbProgressFn,
    user: *mut c_void,
    out_json: *mut *mut c_char,
) -> i32 {
    run_entry(true, handle, src_dir, bundle_dir, call_opts_json, progress, user, out_json)
}

//------------------------------------------------------------------
// 검사 — 번들 index.md 의 okf_version 판 프로필로 (부적합이면 EINVALID, 결과는 채움)
//------------------------------------------------------------------
#[no_mangle]
pub unsafe extern "C" fn okfb_validate(handle: *mut OkfbHandle, bundle_dir: *const c_char, out_json: *mut *mut c_char) -> i32 {
    guard(|| {
        let handle = match handle.as_ref() {
            Some(handle) => handle,
            None => {
                set_error("핸들이 널");
                return Ok(OKFB_EINVAL);
            }
        };
        let bundle_text = read_str(bundle_dir, "")?;
        let bundle_path = PathBuf::from(&bundle_text);
        if !bundle_path.is_dir() {
            set_error(&format!("번들 폴더 없음: {}", bundle_text));
            return Ok(OKFB_EIO);
        }
        let profile = profile_for_bundle(&bundle_path, &[&handle.builder.profile])?;
        let report = validate_bundle(&bundle_path, &profile)?;
        put_json(out_json, &report.to_json(200));
        if !report.is_conformant() {
            set_error("번들이 OKF 적합성 검사를 통과하지 못함");
            return Ok(OKFB_EINVALID);
        }
        Ok(OKFB_OK)
    })
}

//------------------------------------------------------------------
// [bong][2026-12-16] 검사 확장 (AR-002) — 옵션 JSON 으로 경고 전부 · 오류장부 · 규칙 켜기
// => 기존 okfb_validate 는 시그니처 · 기본 동작(경고 200개) 그대로 두고(ABI 호환) 새 기능은 여기로
// -in : bundle_dir = 번들 루트
// -in : options_json = '{"all_warnings": true, "errorbook": "/…/.okf-lint/errorbook.yaml", "rules": {"status_trust_mismatch": false}}'
//       (널 · '' 이면 기본값 = okfb_validate 와 같은 결과 + 항목 id 등 추가 필드)
// -out: out_json = 검사 결과 JSON (부적합이면 EINVALID 를 돌려주되 결과는 채움)
//------------------------------------------------------------------
#[no_mangle]
pub unsafe extern "C" fn okfb_validate_ex(
    handle: *mut OkfbHandle,
    bundle_dir: *const c_char,
    options_json: *const c_char,
    out_json: *mut *mut c_char,
) -> i32 {
    guard(|| {
        // 1) 핸들
        let handle = match handle.as_ref() {
            Some(handle) => handle,
            None => {
                set_error("핸들이 널");
                return Ok(OKFB_EINVAL);
            }
        };
        // 2) 번들 폴더
        let bundle_text = read_str(bundle_dir, "")?;
        let bundle_path = PathBuf::from(&bundle_text);
        if !bundle_path.is_dir() {
            set_error(&format!("번들 폴더 없음: {}", bundle_text));
            return Ok(OKFB_EIO);
        }
        // 3) 옵션 (잘못된 JSON 은 EINVAL)
        let options_text = read_str(options_json, "")?;
        let options = match LintOptions::from_json(&options_text) {
            Ok(options) => options,
            Err(error) => {
                set_error(&error);
                return Ok(OKFB_EINVAL);
            }
        };
        // 4) 검사 + 오류장부 (CLI okfb validate 와 같은 함수)
        let profile = profile_for_bundle(&bundle_path, &[&handle.builder.profile])?;
        let now = okfb_core::build::now_iso();
        let report = lint_bundle(&bundle_path, &profile, &options, &now)?;
        put_json(out_json, &report.to_json(options.max_warnings()));
        // 5) 적합성
        if !report.is_conformant() {
            set_error("번들이 OKF 적합성 검사를 통과하지 못함");
            return Ok(OKFB_EINVALID);
        }
        Ok(OKFB_OK)
    })
}

//------------------------------------------------------------------
// 판 옮기기 (원본 파싱 · LLM 없이) — 켜져 있으면 git 로컬 커밋
//------------------------------------------------------------------
#[no_mangle]
pub unsafe extern "C" fn okfb_migrate(
    handle: *mut OkfbHandle,
    bundle_dir: *const c_char,
    to_okf_version: *const c_char,
    call_opts_json: *const c_char,
    out_json: *mut *mut c_char,
) -> i32 {
    guard(|| {
        let handle = match handle.as_ref() {
            Some(handle) => handle,
            None => {
                set_error("핸들이 널");
                return Ok(OKFB_EINVAL);
            }
        };
        let _running = match handle.running.try_lock() {
            Ok(lock) => lock,
            Err(_) => {
                set_error("이 핸들은 다른 작업 중");
                return Ok(OKFB_EBUSY);
            }
        };
        let bundle_path = PathBuf::from(read_str(bundle_dir, "")?);
        let version = read_str(to_okf_version, "")?;
        let call = CallOptions::from_json(&read_str(call_opts_json, "{}")?)?;
        // [bong][2026-12-10] 핸들의 형식 프로필과 같은 판이면 그것 (바깥 프로필 파일로 연 새 판), 아니면 박힌 것
        let handle_profile = &handle.builder.profile;
        let loaded = if handle_profile.okf_version == version {
            Ok(handle_profile.clone())
        } else {
            FormatProfile::load(Some(&version), None)
        };
        let to_profile = match loaded {
            Ok(profile) => profile,
            Err(error) => {
                set_error(&error);
                return Ok(OKFB_EINVAL);
            }
        };
        let _busy = match BusyGuard::acquire(&bundle_path) {
            Ok(guard) => guard,
            Err(code) => return Ok(code),
        };
        let now = if call.now.is_empty() { okfb_core::build::now_iso() } else { call.now.clone() };
        let mut report = migrate_bundle(&bundle_path, &to_profile, &handle.builder.profile, &now, call.dry_run)?;
        if handle.options.git.commit && !call.dry_run {
            let message = format!("okf-builder {} migrate: OKF {} → {}", env!("CARGO_PKG_VERSION"), report["from"].as_str().unwrap_or(""), version);
            report["git"] = okfb_core::git::commit_bundle(&bundle_path, &handle.options.git, &message);
        }
        put_json(out_json, &report);
        Ok(OKFB_OK)
    })
}

//------------------------------------------------------------------
// 문서 하나의 요약표 (LLM 에 무엇이 들어가는지)
//------------------------------------------------------------------
#[no_mangle]
pub unsafe extern "C" fn okfb_profile(handle: *mut OkfbHandle, file_path: *const c_char, out_json: *mut *mut c_char) -> i32 {
    guard(|| {
        let handle = match handle.as_ref() {
            Some(handle) => handle,
            None => {
                set_error("핸들이 널");
                return Ok(OKFB_EINVAL);
            }
        };
        let path_text = read_str(file_path, "")?;
        let card = handle.builder.profile_file(Path::new(&path_text))?;
        put_json(out_json, &card);
        Ok(OKFB_OK)
    })
}

//------------------------------------------------------------------
// [bong][2026-12-10] 개념의 신뢰 등급 (unverified < machine-confirmed < human-reviewed)
// => verified[].by 가 사람 · 팀 행위자면 사람 검토, 다른 확인 이벤트가 있으면 기계 확인, 없으면 미확인
//------------------------------------------------------------------
fn trust_tier_of(meta: &serde_json::Map<String, Value>) -> &'static str {
    let events: Vec<&Value> = match meta.get("verified") {
        Some(Value::Array(items)) => items.iter().collect(),
        Some(Value::Object(_)) => vec![meta.get("verified").unwrap()],
        _ => Vec::new(),
    };
    let mut has_machine = false;
    for event in events {
        let actor = event.get("by").and_then(|value| value.as_str()).unwrap_or("");
        if actor.is_empty() {
            continue; // by 가 빠진 확인은 무시 (검사기와 같음)
        }
        if actor.starts_with("human:") || actor.starts_with("team:") {
            return "human-reviewed";
        }
        has_machine = true;
    }
    if has_machine {
        "machine-confirmed"
    } else {
        "unverified"
    }
}

//------------------------------------------------------------------
// [bong][2026-12-10] 번들 하나를 JSON 으로 (호스트가 OKF 파서를 따로 두지 않게)
// -out: {"root","okf_version","metadata","concepts":[{rel_path, concept_id, type, title, description,
//        status, trust, tags, meta, body, links:{본문 링크 대상 글: 번들 안 경로 | null}}],
//        "non_concepts","parse_errors"}
//------------------------------------------------------------------
fn bundle_json(bundle_path: &Path, profile: &FormatProfile) -> Result<Value, String> {
    use okfb_core::model::{concept_id_from_path, link_target_of, load_bundle, resolve_bundle_path, MARKDOWN_LINK};
    let bundle = load_bundle(bundle_path, profile)?;
    let mut concepts: Vec<Value> = Vec::with_capacity(bundle.concepts.len());
    for concept in &bundle.concepts {
        // 본문 링크 대상 → 번들 안 경로 (외부 · 루트 밖이면 null)
        let mut links = serde_json::Map::new();
        for captures in MARKDOWN_LINK.captures_iter(&concept.body) {
            let raw_target = link_target_of(&captures);
            if links.contains_key(&raw_target) {
                continue;
            }
            let resolved = resolve_bundle_path(&raw_target, &concept.rel_path, profile);
            links.insert(raw_target, resolved.map(Value::String).unwrap_or(Value::Null));
        }
        let tags = match concept.meta.get("tags") {
            Some(Value::Array(items)) => Value::Array(items.clone()),
            _ => Value::Array(Vec::new()),
        };
        concepts.push(json!({
            "rel_path": concept.rel_path,
            "concept_id": concept_id_from_path(&concept.rel_path),
            "type": concept.type_name(),
            "title": concept.title(),
            "description": concept.description(),
            "status": concept.status(profile),
            "trust": trust_tier_of(&concept.meta),
            "tags": tags,
            "meta": Value::Object(concept.meta.clone()),
            "body": concept.body,
            "links": Value::Object(links),
        }));
    }
    let parse_errors: Vec<Value> = bundle.parse_errors.iter().map(|(path, error)| json!({"path": path, "error": error})).collect();
    Ok(json!({
        "root": bundle_path.to_string_lossy(),
        "okf_version": bundle.okf_version(),
        "metadata": Value::Object(bundle.metadata.clone()),
        "concepts": concepts,
        "non_concepts": bundle.non_concepts,
        "parse_errors": parse_errors,
    }))
}

//------------------------------------------------------------------
// [bong][2026-12-10] 번들 읽기 — 개념들을 앞머리(내부 이름) · 본문 · 풀린 링크와 함께 JSON 으로
// => 번들 index.md 의 okf_version 판 프로필로 읽는다 (판 이름이 달라도 내부 이름으로 맞춰 줌)
//------------------------------------------------------------------
#[no_mangle]
pub unsafe extern "C" fn okfb_read_bundle(handle: *mut OkfbHandle, bundle_dir: *const c_char, out_json: *mut *mut c_char) -> i32 {
    guard(|| {
        let handle = match handle.as_ref() {
            Some(handle) => handle,
            None => {
                set_error("핸들이 널");
                return Ok(OKFB_EINVAL);
            }
        };
        let bundle_text = read_str(bundle_dir, "")?;
        let bundle_path = PathBuf::from(&bundle_text);
        if !bundle_path.is_dir() {
            set_error(&format!("번들 폴더 없음: {}", bundle_text));
            return Ok(OKFB_EIO);
        }
        let profile = profile_for_bundle(&bundle_path, &[&handle.builder.profile])?;
        let result = bundle_json(&bundle_path, &profile)?;
        put_json(out_json, &result);
        Ok(OKFB_OK)
    })
}

//------------------------------------------------------------------
// 쓸 수 있는 OKF 판 목록
//------------------------------------------------------------------
#[no_mangle]
pub unsafe extern "C" fn okfb_formats(handle: *mut OkfbHandle, out_json: *mut *mut c_char) -> i32 {
    guard(|| {
        let formats = match handle.as_ref() {
            Some(handle) => handle.builder.formats(),
            None => {
                set_error("핸들이 널");
                return Ok(OKFB_EINVAL);
            }
        };
        put_json(out_json, &formats);
        Ok(OKFB_OK)
    })
}

//----------------------------------------------------------------------
// 판 글을 한 번만 만들어 두는 작은 칸 (once_cell 의존을 늘리지 않으려고 std OnceLock)
//----------------------------------------------------------------------
mod once_cell_lite {
    use std::ffi::CString;
    use std::sync::OnceLock;

    pub struct Lazy {
        cell: OnceLock<CString>,
    }

    impl Lazy {
        pub const fn new() -> Lazy {
            Lazy { cell: OnceLock::new() }
        }

        pub fn get(&self) -> &CString {
            self.cell.get_or_init(|| {
                let formats: Vec<&str> = okfb_core::format::BUILTIN_FORMATS.iter().map(|(version, _)| *version).collect();
                let text = format!(
                    "{} okf={} sdp>={} prompts={}",
                    env!("CARGO_PKG_VERSION"),
                    formats.join(","),
                    okfb_core::options::SdpOptions::default().min_version,
                    okfb_core::plan::PLAN_PROMPT_VERSION
                );
                CString::new(text).unwrap_or_default()
            })
        }
    }
}
