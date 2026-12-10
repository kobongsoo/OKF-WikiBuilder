//----------------------------------------------------------------------
// 열기 옵션 · 호출 옵션 (설계서 3.3 · 3.4) — JSON 으로 받아 기본값을 채운다
// - 모든 값은 생략할 수 있다
// - 비밀값(API 키)은 받지 않는다 → llm.api_key_env 에 '환경변수 이름' 만 받는다
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let options = Options::from_json(r#"{"plan": {"mode": "rule"}, "kinds": "company-v1"}"#)?;
//--------------------------------------------------------------------------------

use serde::Deserialize;
use serde_json::Value;

//----------------------------------------------------------------------
// 기본값 함수들 (serde default)
//----------------------------------------------------------------------
//------------------------------------------------------------------
// [bong][2026-12-10] serde 오류 글을 알아보기 쉽게
// -in : "unknown field `modle`, expected one of `url`, `model` at line 1 column 20"
// -out: "모르는 키 'modle' (쓸 수 있는 키: url, model) at line 1 column 20"
//------------------------------------------------------------------
pub fn explain_serde_error(message: &str) -> String {
    let prefix = "unknown field `";
    let start = match message.find(prefix) {
        Some(index) => index + prefix.len(),
        None => return message.to_string(),
    };
    let rest = &message[start..];
    let key_end = rest.find('`').unwrap_or(rest.len());
    let key = &rest[..key_end];
    // 'expected one of `a`, `b`' 또는 'expected `a`' 부분 → 'a, b'
    let mut allowed: Vec<String> = Vec::new();
    let mut tail = "";
    if let Some(expected_index) = rest.find("expected ") {
        let expected_text = &rest[expected_index + "expected ".len()..];
        let list_end = expected_text.find(" at line").unwrap_or(expected_text.len());
        tail = &expected_text[list_end..];
        for piece in expected_text[..list_end].split('`') {
            let is_name = !piece.is_empty() && !piece.contains(',') && !piece.contains("one of") && piece.trim() == piece;
            if is_name {
                allowed.push(piece.to_string());
            }
        }
    }
    format!("모르는 키 '{}' (쓸 수 있는 키: {}){}", key, allowed.join(", "), tail)
}

fn default_true() -> bool {
    true
}
fn default_min_version() -> String {
    "0.7.0".to_string()
}
fn default_llm_url() -> String {
    "http://localhost:8000/v1/chat/completions".to_string()
}
fn default_temperature() -> f64 {
    0.0
}
fn default_max_tokens() -> u32 {
    8192
}
fn default_timeout() -> u64 {
    600
}
fn default_retry() -> u32 {
    2
}
fn default_concurrency() -> u32 {
    1
}
fn default_okf_version() -> String {
    "0.3".to_string()
}
fn default_kinds() -> String {
    "default".to_string()
}
fn default_first_page_chars() -> usize {
    1500
}
fn default_max_headings() -> usize {
    60
}
fn default_pattern_samples() -> usize {
    3
}
fn default_max_lines() -> usize {
    40
}
fn default_plan_mode() -> String {
    "llm".to_string()
}
fn default_min_units() -> usize {
    2
}
fn default_min_coverage() -> f64 {
    0.9
}
fn default_max_concepts() -> usize {
    12
}
fn default_max_input_chars() -> usize {
    24000
}
fn default_chapter_min_units() -> usize {
    40
}
fn default_git_author() -> String {
    "okf-builder <okf-builder@localhost>".to_string()
}
fn default_extension_prefix() -> String {
    "x-okfb-".to_string()
}
fn default_source_scheme() -> String {
    "okfb-source".to_string()
}
fn default_source_path_note() -> String {
    "원본 폴더 기준".to_string()
}
fn default_source_location() -> String {
    "원본 폴더".to_string()
}
fn default_generator() -> String {
    "okf-builder".to_string()
}
fn default_generator_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}
fn default_validator() -> String {
    "okf-validate".to_string()
}
fn default_quote_check() -> String {
    "okf-quote-check".to_string()
}
fn default_domain_fallback() -> String {
    "기타".to_string()
}

//----------------------------------------------------------------------
// sdp
//----------------------------------------------------------------------
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct SdpOptions {
    #[serde(default)]
    pub lib: String, // struct_docparse 경로 (비면 환경변수 OKFB_SDP_LIB)
    #[serde(default)]
    pub options: Value, // sdp_open 옵션 (null 이면 OCR 켬 · inline)
    #[serde(default = "default_min_version")]
    pub min_version: String,
}

impl Default for SdpOptions {
    fn default() -> Self {
        SdpOptions { lib: String::new(), options: Value::Null, min_version: default_min_version() }
    }
}

//----------------------------------------------------------------------
// LLM (OpenAI 호환 /v1/chat/completions)
//----------------------------------------------------------------------
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct LlmOptions {
    #[serde(default = "default_llm_url")]
    pub url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub label: String, // generated.by 에 붙는 짧은 이름 ('qwen4-q2')
    #[serde(default)]
    pub api_key_env: String, // 키가 든 환경변수 이름 (키 자체는 받지 않음)
    #[serde(default = "default_temperature")]
    pub temperature: f64,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_timeout")]
    pub timeout_sec: u64,
    #[serde(default = "default_retry")]
    pub retry: u32,
    #[serde(default)]
    pub json_schema: bool, // 서버가 response_format(json_schema)을 받는지
    #[serde(default = "default_concurrency")]
    pub concurrency: u32,
    #[serde(default)]
    pub required: bool, // true 면 LLM 이 안 될 때 빌드 실패, false 면 규칙으로 물러섬
    #[serde(default)]
    pub enable_thinking: bool, // chat_template_kwargs.enable_thinking (기본 끔 — JSON 만 받으려고)
}

impl Default for LlmOptions {
    fn default() -> Self {
        serde_json::from_value(Value::Object(Default::default())).unwrap()
    }
}

//----------------------------------------------------------------------
// 번들 정보
//----------------------------------------------------------------------
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct BundleOptions {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub domains: Value, // 주제 목록 파일 경로(글) 또는 목록(배열) — 비면 주제 판정 안 함 (설계서 4.11)
}

//----------------------------------------------------------------------
// OKF 형식 (설계서 4.10)
//----------------------------------------------------------------------
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct FormatOptions {
    #[serde(default = "default_okf_version")]
    pub okf_version: String,
    #[serde(default)]
    pub profile: String, // 바깥 형식 프로필 파일 (비면 DLL 에 박힌 것)
}

impl Default for FormatOptions {
    fn default() -> Self {
        FormatOptions { okf_version: default_okf_version(), profile: String::new() }
    }
}

//----------------------------------------------------------------------
// 문서 요약표 (설계서 4.2)
//----------------------------------------------------------------------
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct ProfileOptions {
    #[serde(default = "default_first_page_chars")]
    pub first_page_chars: usize,
    #[serde(default = "default_max_headings")]
    pub max_headings: usize,
    #[serde(default = "default_pattern_samples")]
    pub pattern_samples: usize,
    #[serde(default = "default_max_lines")]
    pub max_lines: usize, // 요약표 lines 에 넣는 블록 줄 수 상한
}

impl Default for ProfileOptions {
    fn default() -> Self {
        serde_json::from_value(Value::Object(Default::default())).unwrap()
    }
}

//----------------------------------------------------------------------
// 구조 계획 (설계서 4.3 · 4.4)
//----------------------------------------------------------------------
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct PlanOptions {
    #[serde(default = "default_plan_mode")]
    pub mode: String, // 'llm' | 'rule' | 'locked'
    #[serde(default = "default_min_units")]
    pub min_units: usize,
    #[serde(default = "default_min_coverage")]
    pub min_coverage: f64,
}

impl Default for PlanOptions {
    fn default() -> Self {
        serde_json::from_value(Value::Object(Default::default())).unwrap()
    }
}

//----------------------------------------------------------------------
// 요약 개념 (설계서 4.8)
//----------------------------------------------------------------------
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct SummaryOptions {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_max_concepts")]
    pub max_concepts_per_doc: usize,
    #[serde(default = "default_max_input_chars")]
    pub max_input_chars: usize,
}

impl Default for SummaryOptions {
    fn default() -> Self {
        serde_json::from_value(Value::Object(Default::default())).unwrap()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct ChapterIndexOptions {
    #[serde(default = "default_chapter_min_units")]
    pub min_units: usize,
}

impl Default for ChapterIndexOptions {
    fn default() -> Self {
        ChapterIndexOptions { min_units: default_chapter_min_units() }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct PromptOptions {
    #[serde(default)]
    pub plan: String, // 구조 계획 프롬프트 파일 (비면 박힌 것)
    #[serde(default)]
    pub summary: String, // 요약 개념 프롬프트 파일
}

//----------------------------------------------------------------------
// git (설계서 4.12) — 로컬 커밋만, 기본 끔
//----------------------------------------------------------------------
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct GitOptions {
    #[serde(default)]
    pub commit: bool,
    #[serde(default)]
    pub init: bool,
    #[serde(default = "default_git_author")]
    pub author: String,
}

impl Default for GitOptions {
    fn default() -> Self {
        GitOptions { commit: false, init: false, author: default_git_author() }
    }
}

//----------------------------------------------------------------------
// 호스트 맞춤 (확장 키 앞머리 · 원본 위치 글 · 행위자 이름)
// => AgenticRAG 는 extension_prefix 'x-arag-' · source_scheme 'arag-dataset' 을 쓴다
//----------------------------------------------------------------------
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct HostOptions {
    #[serde(default = "default_extension_prefix")]
    pub extension_prefix: String,
    #[serde(default = "default_source_scheme")]
    pub source_scheme: String,
    #[serde(default = "default_source_path_note")]
    pub source_path_note: String,
    #[serde(default = "default_source_location")]
    pub source_location: String,
    #[serde(default = "default_generator")]
    pub generator: String,
    #[serde(default = "default_generator_version")]
    pub generator_version: String,
    #[serde(default = "default_validator")]
    pub validator: String,
    #[serde(default = "default_quote_check")]
    pub quote_check: String,
}

impl Default for HostOptions {
    fn default() -> Self {
        serde_json::from_value(Value::Object(Default::default())).unwrap()
    }
}

impl HostOptions {
    //------------------------------------------------------------------
    // 확장 키 이름 ('chapter' → 'x-arag-chapter')
    //------------------------------------------------------------------
    pub fn ext(&self, name: &str) -> String {
        format!("{}{}", self.extension_prefix, name)
    }
    pub fn generator_actor(&self) -> String {
        format!("process:{}/{}", self.generator, self.generator_version)
    }
    pub fn generator_prefix(&self) -> String {
        format!("process:{}", self.generator)
    }
    pub fn validator_actor(&self) -> String {
        format!("process:{}/{}", self.validator, self.generator_version)
    }
    pub fn quote_actor(&self) -> String {
        format!("process:{}/{}", self.quote_check, self.generator_version)
    }
}

//----------------------------------------------------------------------
// 주제 목록 옵션 안 꼴 (설계서 4.11)
//----------------------------------------------------------------------
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct DomainItem {
    pub name: String,
    #[serde(default)]
    pub hint: String,
    #[serde(default)]
    pub renamed_from: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct DomainList {
    #[serde(default)]
    pub domains: Vec<DomainItem>,
    #[serde(default = "default_domain_fallback")]
    pub fallback: String,
    #[serde(default)]
    pub multi: bool,
    #[serde(default)]
    pub topic_index: bool,
    #[serde(skip)]
    pub name: String, // 목록 이름 (파일 이름)
}

//----------------------------------------------------------------------
// 열기 옵션 전체
//----------------------------------------------------------------------
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct Options {
    #[serde(default)]
    pub sdp: SdpOptions,
    #[serde(default)]
    pub llm: LlmOptions,
    #[serde(default)]
    pub bundle: BundleOptions,
    #[serde(default)]
    pub format: FormatOptions,
    #[serde(default = "default_kinds")]
    pub kinds: String,
    #[serde(default)]
    pub profile: ProfileOptions,
    #[serde(default)]
    pub plan: PlanOptions,
    #[serde(default)]
    pub summary: SummaryOptions,
    #[serde(default)]
    pub chapter_index: ChapterIndexOptions,
    #[serde(default)]
    pub prompts: PromptOptions,
    #[serde(default)]
    pub cache_dir: String,
    #[serde(default)]
    pub git: GitOptions,
    #[serde(default)]
    pub host: HostOptions,
}

impl Options {
    //------------------------------------------------------------------
    // JSON 글 → 옵션 (빈 글 · 'null' 이면 기본값)
    //------------------------------------------------------------------
    pub fn from_json(text: &str) -> Result<Options, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed == "null" {
            return Ok(serde_json::from_value(Value::Object(Default::default())).unwrap());
        }
        match serde_json::from_str::<Options>(trimmed) {
            Ok(options) => Ok(options),
            Err(error) => Err(format!("옵션 JSON 오류: {}", explain_serde_error(&error.to_string()))),
        }
    }
}

//----------------------------------------------------------------------
// 호출 옵션 (okfb_build · okfb_plan)
//----------------------------------------------------------------------
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)] // [bong][2026-12-10] 모르는 키는 오류 (오타가 조용히 무시되지 않게, 설계서 3.2 OKFB_EINVAL)
pub struct CallOptions {
    #[serde(default)]
    pub files: Vec<String>, // 이 글이 들어간 원본만
    #[serde(default)]
    pub only: Option<String>, // 'structure' | 'summary' | null
    #[serde(default)]
    pub force_llm: bool, // LLM 캐시 무시
    #[serde(default)]
    pub replan: Vec<String>, // 이 글이 들어간 원본은 잠금 계획을 무시하고 다시 물음
    #[serde(default)]
    pub dry_run: bool, // 파일을 쓰지 않음
    #[serde(default)]
    pub source_root: String, // rel_path 기준 폴더 (비면 원본 폴더의 부모)
    #[serde(default)]
    pub now: String, // 시각 고정 ('2026-12-10T10:00:00+09:00', 비면 지금) — 재현 시험용
}

impl CallOptions {
    pub fn from_json(text: &str) -> Result<CallOptions, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed == "null" {
            return Ok(CallOptions::default());
        }
        serde_json::from_str::<CallOptions>(trimmed).map_err(|error| format!("호출 옵션 JSON 오류: {}", explain_serde_error(&error.to_string())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let options = Options::from_json("").unwrap();
        assert_eq!(options.plan.mode, "llm");
        assert_eq!(options.kinds, "default");
        assert!(!options.git.commit);
        assert_eq!(options.host.ext("src"), "x-okfb-src");
        let options = Options::from_json(r#"{"host": {"extension_prefix": "x-arag-"}, "llm": {"model": "m"}}"#).unwrap();
        assert_eq!(options.host.ext("src"), "x-arag-src");
        assert_eq!(options.llm.max_tokens, 8192);
    }
}

#[cfg(test)]
mod unknown_key_tests {
    use super::*;

    #[test]
    fn unknown_keys_are_rejected() {
        // 맨 위 · 안쪽 모두 모르는 키는 오류
        let error = Options::from_json(r#"{"plan": {"mode": "rule"}, "kind": "default"}"#).unwrap_err();
        assert!(error.contains("모르는 키 'kind'") && error.contains("kinds"), "{}", error);
        let error = Options::from_json(r#"{"llm": {"modle": "x"}}"#).unwrap_err();
        assert!(error.contains("모르는 키 'modle'") && error.contains("model"), "{}", error);
        let error = CallOptions::from_json(r#"{"file": ["a"]}"#).unwrap_err();
        assert!(error.contains("모르는 키 'file'") && error.contains("files"), "{}", error);
        // 아는 키만이면 통과
        assert!(Options::from_json(r#"{"plan": {"mode": "rule"}, "llm": {"model": "x"}, "sdp": {"options": {"아무": 1}}}"#).is_ok());
    }
}
