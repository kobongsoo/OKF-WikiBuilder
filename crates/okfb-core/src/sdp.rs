//----------------------------------------------------------------------
// struct_docparse(sdp) 라이브러리를 실행 중에 적재해 문서를 블록으로 바꾼다 (설계서 2.1 · ②)
// - sdp-core 를 정적으로 묶지 않는다 → 두 라이브러리가 따로 판을 올리고, pdfium · onnxruntime · OCR 모델은 sdp 묶음 그대로
// - C ABI 1 (Struct-DocParse-OCR-rust/include/struct_docparse.h)
// - 결과는 '<캐시>/parse/<sha256>.json' 에 저장 → 파일이 같으면 다시 파싱하지 않음 (sdp 를 열지도 않음)
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let mut parser = SourceParser::new(Some(lib_path), json!({"ocr": {"enabled": true}}), cache_dir, "0.7.0");
// let (result, from_cache) = parser.parse(&abs_path, &sha256)?;
//--------------------------------------------------------------------------------

use libloading::{Library, Symbol};
use serde_json::{Map, Value};
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};

use crate::model::write_text;

//----------------------------------------------------------------------
// C 함수 꼴 (struct_docparse.h)
//----------------------------------------------------------------------
type SdpVersionFn = unsafe extern "C" fn() -> *const c_char;
type SdpOpenFn = unsafe extern "C" fn(*const c_char, *const c_void, *mut c_void, *mut *mut c_void) -> i32;
type SdpCloseFn = unsafe extern "C" fn(*mut c_void);
type SdpParseFn = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *mut *mut c_char) -> i32;
type SdpFreeFn = unsafe extern "C" fn(*mut c_char);
type SdpLastErrorFn = unsafe extern "C" fn() -> *const c_char;

//------------------------------------------------------------------
// 판 글 비교 => '0.7.0 blocks=11 …' 의 앞 숫자가 min_version 이상인지
// -in : version_text = '0.7.0 blocks=11 chunk=2 ocr=…', min_version = '0.7.0'
//------------------------------------------------------------------
pub fn version_at_least(version_text: &str, min_version: &str) -> bool {
    fn numbers(text: &str) -> Vec<u32> {
        let first_word = text.split_whitespace().next().unwrap_or("");
        let mut parts: Vec<u32> = Vec::new();
        for part in first_word.split('.') {
            let digits: String = part.chars().take_while(|ch| ch.is_ascii_digit()).collect();
            parts.push(digits.parse().unwrap_or(0));
        }
        while parts.len() < 3 {
            parts.push(0);
        }
        parts
    }
    numbers(version_text) >= numbers(min_version)
}

//######################################################################################################
// 적재한 sdp 라이브러리
//######################################################################################################
struct SdpLibrary {
    _library: Library,           // 적재한 라이브러리 (함수 포인터보다 오래 살아야 함)
    handle: *mut c_void,         // sdp_open 핸들
    close_fn: SdpCloseFn,
    parse_fn: SdpParseFn,
    free_fn: SdpFreeFn,
    last_error_fn: SdpLastErrorFn,
    version_text: String,        // '0.7.0 blocks=11 …'
}

impl Drop for SdpLibrary {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.close_fn)(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

//------------------------------------------------------------------
// C 글 → Rust 글 (널이면 '')
//------------------------------------------------------------------
fn c_text(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(pointer).to_string_lossy().to_string() }
}

impl SdpLibrary {
    //------------------------------------------------------------------
    // 라이브러리 적재 + sdp_open
    // -in : lib_path = '/…/lib/libstruct_docparse.dylib', options = sdp_open 옵션, min_version = '0.7.0'
    //------------------------------------------------------------------
    fn open(lib_path: &Path, options: &Value, min_version: &str) -> Result<SdpLibrary, String> {
        // 1) 적재
        let library = match unsafe { Library::new(lib_path) } {
            Ok(library) => library,
            Err(error) => return Err(format!("struct_docparse 적재 실패 {}: {}", lib_path.display(), error)),
        };
        // 2) 함수 찾기
        unsafe {
            let version_fn: Symbol<SdpVersionFn> = library.get(b"sdp_version\0").map_err(|error| error.to_string())?;
            let open_fn: Symbol<SdpOpenFn> = library.get(b"sdp_open\0").map_err(|error| error.to_string())?;
            let close_fn: Symbol<SdpCloseFn> = library.get(b"sdp_close\0").map_err(|error| error.to_string())?;
            let parse_fn: Symbol<SdpParseFn> = library.get(b"sdp_parse\0").map_err(|error| error.to_string())?;
            let free_fn: Symbol<SdpFreeFn> = library.get(b"sdp_free\0").map_err(|error| error.to_string())?;
            let last_error_fn: Symbol<SdpLastErrorFn> =
                library.get(b"sdp_last_error\0").map_err(|error| error.to_string())?;

            // 3) 판 확인
            let version_text = c_text(version_fn());
            if !version_at_least(&version_text, min_version) {
                return Err(format!("struct_docparse 판이 낮음: {} (필요 {} 이상)", version_text, min_version));
            }

            // 4) 열기
            let options_text = CString::new(options.to_string()).unwrap_or_default();
            let mut handle: *mut c_void = std::ptr::null_mut();
            let status = open_fn(options_text.as_ptr(), std::ptr::null(), std::ptr::null_mut(), &mut handle);
            if status != 0 || handle.is_null() {
                return Err(format!("sdp_open 실패 rc={} {}", status, c_text(last_error_fn())));
            }
            Ok(SdpLibrary {
                close_fn: *close_fn,
                parse_fn: *parse_fn,
                free_fn: *free_fn,
                last_error_fn: *last_error_fn,
                handle,
                version_text,
                _library: library,
            })
        }
    }

    //------------------------------------------------------------------
    // 파일 하나 파싱
    // -out: Ok(결과 JSON) | Err('rc=-3 …')
    //------------------------------------------------------------------
    fn parse(&self, path: &Path) -> Result<Value, String> {
        let path_text = CString::new(path.to_string_lossy().to_string()).map_err(|error| error.to_string())?;
        let mut out: *mut c_char = std::ptr::null_mut();
        let status = unsafe { (self.parse_fn)(self.handle, path_text.as_ptr(), std::ptr::null(), &mut out) };
        if status != 0 {
            let message = c_text(unsafe { (self.last_error_fn)() });
            return Err(format!("rc={} {}", status, message));
        }
        let text = c_text(out);
        unsafe { (self.free_fn)(out) }; // DLL 이 준 글은 DLL 이 돌려받음
        serde_json::from_str(&text).map_err(|error| format!("sdp 결과 JSON 오류: {}", error))
    }
}

//######################################################################################################
// 파싱 + 캐시
//######################################################################################################
pub struct SourceParser {
    lib_path: Option<PathBuf>, // struct_docparse 경로 (없으면 캐시만)
    options: Value,            // sdp_open 옵션
    cache_dir: PathBuf,        // '<번들>/.okf-cache/parse'
    min_version: String,       // 필요한 sdp 판
    library: Option<SdpLibrary>, // 처음 필요할 때 적재
    pub version_text: String,  // 적재한 sdp 판 글
    pub parsed_count: usize,   // 이번에 실제로 파싱한 수
}

impl SourceParser {
    //------------------------------------------------------------------
    // 클래스 초기화 => sdp 는 처음 필요할 때 연다 (캐시만으로 끝나면 열지 않음)
    //------------------------------------------------------------------
    pub fn new(lib_path: Option<PathBuf>, options: Value, cache_dir: PathBuf, min_version: &str) -> SourceParser {
        SourceParser {
            lib_path,
            options,
            cache_dir,
            min_version: min_version.to_string(),
            library: None,
            version_text: String::new(),
            parsed_count: 0,
        }
    }

    //------------------------------------------------------------------
    // 문서 하나 파싱 (캐시 우선)
    // -in : abs_path = 원본, sha256 = 캐시 키
    // -out: Ok((결과, from_cache)) | Err(오류)
    //------------------------------------------------------------------
    pub fn parse(&mut self, abs_path: &Path, sha256: &str) -> Result<(Map<String, Value>, bool), String> {
        let cache_path = self.cache_dir.join(format!("{}.json", sha256));

        // 1) 캐시에 있으면 그대로
        if cache_path.is_file() {
            if let Ok(text) = std::fs::read_to_string(&cache_path) {
                if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text) {
                    return Ok((map, true));
                }
            }
        }

        // 2) sdp 적재 (처음 한 번)
        if self.library.is_none() {
            let lib_path = match &self.lib_path {
                Some(path) => path.clone(),
                None => return Err("struct_docparse 경로(sdp.lib)가 없어 파싱할 수 없음".to_string()),
            };
            let library = SdpLibrary::open(&lib_path, &self.options, &self.min_version)?;
            self.version_text = library.version_text.clone();
            self.library = Some(library);
        }

        // 3) 파싱
        let result = self.library.as_ref().unwrap().parse(abs_path)?;
        let mut map = match result {
            Value::Object(map) => map,
            _ => return Err("sdp 결과가 객체가 아님".to_string()),
        };
        self.parsed_count += 1;

        // 4) 청크 · 원문 전체는 무거워서 빼고 저장 (블록만 있으면 됨)
        map.remove("chunks");
        map.remove("raw_text");
        let version_word = self.version_text.split_whitespace().next().unwrap_or("").to_string();
        map.insert("parser_version".to_string(), Value::String(version_word));
        let cache_text = serde_json::to_string(&Value::Object(map.clone())).unwrap_or_default();
        write_text(&cache_path, &cache_text)?;
        Ok((map, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(version_at_least("0.7.0 blocks=11", "0.7.0"));
        assert!(version_at_least("0.10.1", "0.7.0"));
        assert!(!version_at_least("0.6.9 x", "0.7.0"));
    }
}
