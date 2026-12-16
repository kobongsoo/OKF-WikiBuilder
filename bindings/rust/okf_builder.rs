//------------------------------------------------------------------
// okf_builder 러스트 바인딩 — 실행 중에 라이브러리를 여는 방식(libloading)
//=> 이 파일 하나를 프로젝트에 복사해 `mod okf_builder;` 로 쓴다.
//   의존성: libloading = "0.8", serde_json = "1"
//   빌드할 때 .dll/.so/.dylib 가 없어도 되고, 실행할 때 경로를 넘겨 연다.
//
//   let okfb = OkfBuilder::open("lib/libokf_builder.dylib", r#"{"plan":{"mode":"rule"}}"#)?;
//   let result = okfb.build("/data/문서", "/data/위키", "{}", |stage, done, total, item| {
//       println!("{} {}/{} {}", stage, done + 1, total, item);
//       true                                   // false 면 멈춤 (OKFB_ECANCELLED)
//   })?;
//   println!("{}", result["counts"]);
//------------------------------------------------------------------
#![allow(dead_code)]

use std::ffi::{c_char, c_void, CStr, CString};

use libloading::Library;
use serde_json::Value;

// 상태 코드 (include/okf_builder.h 와 같게)
pub const OKFB_OK: i32 = 0;
pub const OKFB_EINVAL: i32 = -1; // 널 포인터 · 잘못된 JSON · 모르는 옵션
pub const OKFB_EIO: i32 = -2; // 폴더를 읽거나 쓸 수 없음
pub const OKFB_ERUNTIME: i32 = -3; // struct_docparse 적재 실패 · 판이 낮음
pub const OKFB_ELLM: i32 = -4; // LLM 서버에 닿지 않음 (llm.required=true 일 때)
pub const OKFB_EINVALID: i32 = -5; // 번들이 형식 검사를 통과하지 못함 (결과 JSON 은 있음)
pub const OKFB_EBUSY: i32 = -6; // 같은 번들을 다른 빌드가 쓰는 중
pub const OKFB_ECANCELLED: i32 = -7; // 진행 콜백이 멈춤
pub const OKFB_EPANIC: i32 = -99;

type LogFn = Option<unsafe extern "C" fn(i32, *const c_char, *mut c_void)>;
type ProgressFn = Option<unsafe extern "C" fn(*const c_char, i32, i32, *const c_char, *mut c_void) -> i32>;
type FnAbi = unsafe extern "C" fn() -> u32;
type FnText = unsafe extern "C" fn() -> *const c_char;
type FnOpen = unsafe extern "C" fn(*const c_char, LogFn, *mut c_void, *mut *mut c_void) -> i32;
type FnClose = unsafe extern "C" fn(*mut c_void);
type FnRun = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char, ProgressFn, *mut c_void, *mut *mut c_char) -> i32;
type FnOnePath = unsafe extern "C" fn(*mut c_void, *const c_char, *mut *mut c_char) -> i32;
// [bong][2026-12-16] okfb_validate_ex (h, 번들, 옵션 JSON, out)
type FnValidateEx = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *mut *mut c_char) -> i32;
type FnMigrate = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char, *mut *mut c_char) -> i32;
type FnFormats = unsafe extern "C" fn(*mut c_void, *mut *mut c_char) -> i32;
type FnFree = unsafe extern "C" fn(*mut c_char);

//------------------------------------------------------------------
// 라이브러리가 돌려준 오류
// -필드: code = 상태 코드 / msg = 오류문 / result = 결과 JSON (OKFB_EINVALID 일 때 있음)
//------------------------------------------------------------------
#[derive(Debug, Clone)]
pub struct OkfbError {
    pub code: i32,
    pub msg: String,
    pub result: Option<Value>,
}

impl std::fmt::Display for OkfbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[okfb {}] {}", self.code, self.msg)
    }
}

impl std::error::Error for OkfbError {}

//------------------------------------------------------------------
// 열린 라이브러리 + 핸들
// -필드: _lib = 라이브러리 (함수 포인터가 가리키므로 끝까지 쥔다) / handle = okfb_open 핸들 / 나머지 = 함수
//------------------------------------------------------------------
pub struct OkfBuilder {
    _lib: Library,
    handle: *mut c_void,
    version_fn: FnText,
    last_error_fn: FnText,
    close_fn: FnClose,
    plan_fn: FnRun,
    build_fn: FnRun,
    validate_fn: FnOnePath,
    validate_ex_fn: Option<FnValidateEx>, // [bong][2026-12-16] 0.1.2 부터 (옛 DLL 이면 None)
    migrate_fn: FnMigrate,
    profile_fn: FnOnePath,
    formats_fn: FnFormats,
    free_fn: FnFree,
}

// 진행 콜백 다리 — user 포인터 = &mut 호스트 클로저
unsafe extern "C" fn progress_bridge(stage: *const c_char, done: i32, total: i32, item: *const c_char, user: *mut c_void) -> i32 {
    let callback = &mut *(user as *mut &mut dyn FnMut(&str, i32, i32, &str) -> bool);
    let stage_text = CStr::from_ptr(stage).to_string_lossy();
    let item_text = CStr::from_ptr(item).to_string_lossy();
    let keep_going = callback(&stage_text, done, total, &item_text);
    if keep_going {
        0
    } else {
        1 // 0 이 아니면 DLL 이 멈춤
    }
}

impl OkfBuilder {
    //------------------------------------------------------------------
    // 라이브러리 열기 + okfb_open
    // -in : lib_path = 'lib/libokf_builder.dylib', options_json = '{"plan":{"mode":"rule"}}'
    //------------------------------------------------------------------
    pub fn open(lib_path: &str, options_json: &str) -> Result<OkfBuilder, OkfbError> {
        let to_error = |msg: String| OkfbError { code: OKFB_ERUNTIME, msg, result: None };
        unsafe {
            let lib = Library::new(lib_path).map_err(|e| to_error(format!("라이브러리를 열 수 없음 {}: {}", lib_path, e)))?;
            // 1) ABI 판 확인
            let abi: FnAbi = *lib.get::<FnAbi>(b"okfb_abi_version\0").map_err(|e| to_error(e.to_string()))?;
            if abi() != 1 {
                return Err(to_error(format!("ABI 판이 다름: {}", abi())));
            }
            // 2) 함수 꺼내기
            macro_rules! get {
                ($name:literal) => {
                    *lib.get($name).map_err(|e| to_error(e.to_string()))?
                };
            }
            let open_fn: FnOpen = get!(b"okfb_open\0");
            let mut builder = OkfBuilder {
                version_fn: get!(b"okfb_version\0"),
                last_error_fn: get!(b"okfb_last_error\0"),
                close_fn: get!(b"okfb_close\0"),
                plan_fn: get!(b"okfb_plan\0"),
                build_fn: get!(b"okfb_build\0"),
                validate_fn: get!(b"okfb_validate\0"),
                validate_ex_fn: lib.get::<FnValidateEx>(b"okfb_validate_ex\0").ok().map(|symbol| *symbol),
                migrate_fn: get!(b"okfb_migrate\0"),
                profile_fn: get!(b"okfb_profile\0"),
                formats_fn: get!(b"okfb_formats\0"),
                free_fn: get!(b"okfb_free\0"),
                handle: std::ptr::null_mut(),
                _lib: lib,
            };
            // 3) 핸들 열기
            let options = CString::new(options_json).map_err(|e| to_error(e.to_string()))?;
            let code = open_fn(options.as_ptr(), None, std::ptr::null_mut(), &mut builder.handle);
            builder.check(code, None)?;
            Ok(builder)
        }
    }

    // DLL 판 글 ("0.1.0 okf=0.3 sdp>=0.7.0 prompts=plan-p2")
    pub fn version(&self) -> String {
        unsafe { CStr::from_ptr((self.version_fn)()).to_string_lossy().to_string() }
    }

    // 상태 코드 → 오류
    fn check(&self, code: i32, result: Option<Value>) -> Result<(), OkfbError> {
        if code == OKFB_OK {
            return Ok(());
        }
        let msg = unsafe { CStr::from_ptr((self.last_error_fn)()).to_string_lossy().to_string() };
        Err(OkfbError { code, msg, result })
    }

    // DLL 이 준 char* → JSON (그리고 okfb_free)
    fn take_json(&self, pointer: *mut c_char) -> Value {
        if pointer.is_null() {
            return Value::Null;
        }
        let text = unsafe { CStr::from_ptr(pointer).to_string_lossy().to_string() };
        unsafe { (self.free_fn)(pointer) };
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    // plan · build 공통
    fn run(&self, function: FnRun, src_dir: &str, bundle_dir: &str, call_json: &str, mut progress: impl FnMut(&str, i32, i32, &str) -> bool) -> Result<Value, OkfbError> {
        let src = CString::new(src_dir).unwrap();
        let bundle = CString::new(bundle_dir).unwrap();
        let call = CString::new(call_json).unwrap();
        let mut callback: &mut dyn FnMut(&str, i32, i32, &str) -> bool = &mut progress;
        let user = &mut callback as *mut &mut dyn FnMut(&str, i32, i32, &str) -> bool as *mut c_void;
        let mut out: *mut c_char = std::ptr::null_mut();
        let code = unsafe { function(self.handle, src.as_ptr(), bundle.as_ptr(), call.as_ptr(), Some(progress_bridge), user, &mut out) };
        let result = self.take_json(out);
        self.check(code, if result.is_null() { None } else { Some(result.clone()) })?;
        Ok(result)
    }

    //------------------------------------------------------------------
    // 만들기 — src_dir = 폴더 하나 또는 JSON 배열 글 '["/a","/b"]'
    // -option : call_json = 호출 옵션 '{"files":["경조사"]}' (빈 객체 '{}' 가능)
    //------------------------------------------------------------------
    pub fn build(&self, src_dir: &str, bundle_dir: &str, call_json: &str, progress: impl FnMut(&str, i32, i32, &str) -> bool) -> Result<Value, OkfbError> {
        self.run(self.build_fn, src_dir, bundle_dir, call_json, progress)
    }

    // 계획만 (okf.lock.json 만 씀)
    pub fn plan(&self, src_dir: &str, bundle_dir: &str, call_json: &str, progress: impl FnMut(&str, i32, i32, &str) -> bool) -> Result<Value, OkfbError> {
        self.run(self.plan_fn, src_dir, bundle_dir, call_json, progress)
    }

    // 형식 검사
    pub fn validate(&self, bundle_dir: &str) -> Result<Value, OkfbError> {
        let bundle = CString::new(bundle_dir).unwrap();
        let mut out: *mut c_char = std::ptr::null_mut();
        let code = unsafe { (self.validate_fn)(self.handle, bundle.as_ptr(), &mut out) };
        let result = self.take_json(out);
        self.check(code, None)?;
        Ok(result)
    }

    // [bong][2026-12-16] 검사 확장 (0.1.2) — 경고 전부 · 오류장부
    // -in : all_warnings = 경고를 200개에서 자르지 않음, errorbook = 오류장부 경로 ('' 이면 안 씀)
    pub fn validate_ex(&self, bundle_dir: &str, all_warnings: bool, errorbook: &str) -> Result<Value, OkfbError> {
        let function = match self.validate_ex_fn {
            Some(function) => function,
            None => return Err(OkfbError { code: OKFB_ERUNTIME, msg: "DLL 에 okfb_validate_ex 가 없음 (0.1.2 이상으로 다시 빌드)".into(), result: None }),
        };
        let bundle = CString::new(bundle_dir).unwrap();
        let options_text = serde_json::json!({"all_warnings": all_warnings, "errorbook": errorbook}).to_string();
        let options = CString::new(options_text).unwrap();
        let mut out: *mut c_char = std::ptr::null_mut();
        let code = unsafe { function(self.handle, bundle.as_ptr(), options.as_ptr(), &mut out) };
        let result = self.take_json(out);
        self.check(code, Some(result.clone()))?;
        Ok(result)
    }

    // 판 옮기기 (원본 · LLM 없이)
    pub fn migrate(&self, bundle_dir: &str, to_version: &str, call_json: &str) -> Result<Value, OkfbError> {
        let bundle = CString::new(bundle_dir).unwrap();
        let version = CString::new(to_version).unwrap();
        let call = CString::new(call_json).unwrap();
        let mut out: *mut c_char = std::ptr::null_mut();
        let code = unsafe { (self.migrate_fn)(self.handle, bundle.as_ptr(), version.as_ptr(), call.as_ptr(), &mut out) };
        let result = self.take_json(out);
        self.check(code, None)?;
        Ok(result)
    }

    // 문서 하나의 요약표 (LLM 에 들어가는 것)
    pub fn profile(&self, file_path: &str) -> Result<Value, OkfbError> {
        let path = CString::new(file_path).unwrap();
        let mut out: *mut c_char = std::ptr::null_mut();
        let code = unsafe { (self.profile_fn)(self.handle, path.as_ptr(), &mut out) };
        let result = self.take_json(out);
        self.check(code, None)?;
        Ok(result)
    }

    // 지원하는 OKF 판
    pub fn formats(&self) -> Result<Value, OkfbError> {
        let mut out: *mut c_char = std::ptr::null_mut();
        let code = unsafe { (self.formats_fn)(self.handle, &mut out) };
        let result = self.take_json(out);
        self.check(code, None)?;
        Ok(result)
    }
}

impl Drop for OkfBuilder {
    // 핸들 닫기
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.close_fn)(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}
