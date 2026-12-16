//----------------------------------------------------------------------
// ⑨ 번들 검사 — 스펙 적합성(오류) + 빌더 규칙(경고) (okf.validate 를 옮김)
// - 출처 : OKF SPEC §11.1(번들 적합성) · §8(index.md) · §9(log.md) · §5(필드) · §6(링크)
// - 오류(error) : 스펙 적합성을 깨는 것 → 하나라도 있으면 번들이 적합하지 않다
// - 경고(warning) : 적합하지만 고쳐야 할 것 (깨진 링크, 출처 없음, 각주 불일치, 이름 규칙 …)
// - 키 이름 · status 값 · 시각 키 · 경로 키는 형식 프로필(formats/okf-<판>.yaml)을 따른다
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let report = validate_bundle(Path::new("/…/bundles/company"), &profile)?;
// println!("{}", report.to_json());
//--------------------------------------------------------------------------------

use chrono::{DateTime, FixedOffset, NaiveDate, Utc};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::format::FormatProfile;
use crate::model::{
    link_target_of, load_bundle, read_text, resolve_bundle_path, split_frontmatter, value_text, Bundle, Concept, MARKDOWN_LINK,
};
use crate::text::{char_len, collapse_spaces, nfc, sha256_hex, MAX_SLUG_CHARS, SLUG_HASH_CHARS, FORBIDDEN_SLUG_CHARS};

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
static LOG_DATE_HEADING: Lazy<Regex> = Lazy::new(|| Regex::new(r"^##\s+(\d{4}-\d{2}-\d{2})\s*$").unwrap()); // log.md 날짜 제목
static FOOTNOTE_REFERENCE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\[\^([^\]\s]+)\]").unwrap()); // [^s1] (뒤 ':' 는 손으로 거름)
static FOOTNOTE_DEFINITION: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?m)^\[\^([^\]\s]+)\]:").unwrap()); // [^s1]: …
static SECTION_HEADING: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?m)^#{1,6}\s+\S").unwrap());
static DATE_ONLY: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").unwrap());
static WHITESPACE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s").unwrap());
// [bong][2026-12-16] AR-002 상수
pub const ISSUE_ID_CHARS: usize = 12;       // 항목 id 길이 (sha256 16진 앞 12자)
const MAX_SUGGEST_DISTANCE: usize = 2;      // 수정 제안 편집 거리 한도 (2 이하인 후보가 하나뿐일 때만 제안)
const MIN_FUZZY_CHARS: usize = 4;           // 편집 거리 비교를 할 최소 이름 길이 (짧은 이름은 엉뚱한 것이 걸림)

//------------------------------------------------------------------
// RFC 3339 시각 · 날짜 글 읽기 (§5 : 날짜만이면 그날 0시 UTC, 오프셋 없는 시각은 무효)
// -in : text = '2026-12-09T10:00:00+09:00' | '2026-12-09' | '2026-12-09T10:00:00Z'
// -out: Option<DateTime<FixedOffset>>
//------------------------------------------------------------------
pub fn parse_timestamp(text: &str) -> Option<DateTime<FixedOffset>> {
    let value = text.trim();
    //-------------------------------------------------------------------
    if DATE_ONLY.is_match(value) {
        let day = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
        let midnight = day.and_hms_opt(0, 0, 0)?;
        return Some(DateTime::<Utc>::from_naive_utc_and_offset(midnight, Utc).fixed_offset());
    }
    //-------------------------------------------------------------------
    let normalized = value.replace('Z', "+00:00").replace('z', "+00:00");
    if let Ok(parsed) = DateTime::parse_from_rfc3339(&normalized) {
        return Some(parsed);
    }
    // Python fromisoformat 이 받는 다른 꼴 (초 없음 · 공백 구분)
    for format in ["%Y-%m-%dT%H:%M%:z", "%Y-%m-%d %H:%M:%S%:z", "%Y-%m-%d %H:%M%:z", "%Y-%m-%dT%H:%M:%S%.f%:z"] {
        if let Ok(parsed) = DateTime::parse_from_str(&normalized, format) {
            return Some(parsed);
        }
    }
    None
}

//######################################################################################################
// [bong][2026-12-16] 검사 항목 하나 (AR-002) — 예전 (경로, 코드, 설명) 튜플을 구조체로 바꿈
// => issue_id(안정 id) · target(링크 대상 등) · suggestion(수정 제안) · 오류장부 추적 값을 함께 담는다
//######################################################################################################
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Issue {
    pub issue_id: String,   // sha256(code \0 경로 \0 대상) 앞 12자 — 메시지 글은 넣지 않음 (문구를 고쳐도 id 유지)
    pub code: String,       // 규칙 코드 ('broken_link', 'orphan_concept' …)
    pub path: String,       // 번들 안 경로 ('notes/a.md')
    pub target: String,     // 대상 (링크 대상 · 각주 id · 정규화한 제목 …), 없으면 ''
    pub message: String,    // 사람이 읽는 설명
    pub suggestion: String, // 수정 제안 (대상 개념 경로 '/notes/b.md'), 없으면 ''
    pub status: String,     // 오류장부 비교 결과 'new' | 'open' (오류장부를 안 쓰면 '')
    pub first_seen: String, // 처음 본 날짜 'YYYY-MM-DD' (오류장부를 안 쓰면 '')
    pub last_seen: String,  // 마지막으로 본 날짜 (오류장부를 안 쓰면 '')
}

//------------------------------------------------------------------
// [bong][2026-12-16] 항목 id 계산 (AR-002 결정 3)
// -in : code = 'broken_link', path = 'notes/a.md', target = '/notes/b.md'
// -out: String = 16진 12자 ('a1b2c3d4e5f6')
//------------------------------------------------------------------
pub fn make_issue_id(code: &str, path: &str, target: &str) -> String {
    // 각 값 사이에 \0 을 넣어 'ab'+'c' 와 'a'+'bc' 가 같은 id 가 되지 않게 함
    let joined = format!("{}\0{}\0{}", code, path, target);
    let digest = sha256_hex(joined.as_bytes());
    digest[..ISSUE_ID_CHARS].to_string()
}

impl Issue {
    //------------------------------------------------------------------
    // 항목 → JSON (빈 값 필드는 넣지 않음 — 기존 결과 JSON 과 호환되게 추가만)
    // -out: Value = {"issue_id","path","code","message", ["target"], ["suggestion"], ["status","first_seen","last_seen"]}
    //------------------------------------------------------------------
    pub fn to_json(&self, severity: &str) -> Value {
        let mut item = Map::new();
        item.insert("issue_id".into(), json!(self.issue_id));
        item.insert("path".into(), json!(self.path));
        item.insert("code".into(), json!(self.code));
        item.insert("severity".into(), json!(severity)); // error | warning
        item.insert("message".into(), json!(self.message));
        if !self.target.is_empty() {
            item.insert("target".into(), json!(self.target));
        }
        if !self.suggestion.is_empty() {
            item.insert("suggestion".into(), json!(self.suggestion));
        }
        // 오류장부를 썼을 때만 추적 값
        if !self.status.is_empty() {
            item.insert("status".into(), json!(self.status));
            item.insert("first_seen".into(), json!(self.first_seen));
            item.insert("last_seen".into(), json!(self.last_seen));
        }
        Value::Object(item)
    }
}

//######################################################################################################
// [bong][2026-12-16] 검사 옵션 (AR-002) — DLL okfb_validate_ex · CLI 가 넘김
//######################################################################################################
#[derive(Debug, Clone, Default)]
pub struct ValidateOptions {
    // status 가 stable 인데 verified 기록이 없는 개념을 잡을지 (default=false)
    // => 형식 프로필의 status_default 가 stable 이라 LLM 이 만든 개념 대부분이 걸릴 수 있어 기본 꺼짐
    pub status_trust_mismatch: bool,
}

//######################################################################################################
// 검사 결과
//######################################################################################################
#[derive(Debug, Default)]
pub struct ValidationReport {
    pub root: String,             // 번들 루트
    pub errors: Vec<Issue>,       // 적합성 위반 (error)
    pub warnings: Vec<Issue>,     // 고칠 것 (warning)
    pub concept_count: usize,     // 개념 수
    pub errorbook: Option<Value>, // [bong][2026-12-16] 오류장부를 썼으면 {path, summary, closed, warning}
}

impl ValidationReport {
    pub fn is_conformant(&self) -> bool {
        self.errors.is_empty()
    }
    fn add_error(&mut self, path: &str, code: &str, message: String) {
        self.add_error_target(path, code, "", message);
    }
    fn add_warning(&mut self, path: &str, code: &str, message: String) {
        self.add_warning_full(path, code, "", message, String::new());
    }

    //------------------------------------------------------------------
    // [bong][2026-12-16] 대상이 있는 오류 (같은 파일에 같은 코드가 여러 번 나올 수 있는 규칙)
    //------------------------------------------------------------------
    fn add_error_target(&mut self, path: &str, code: &str, target: &str, message: String) {
        let issue = Issue { code: code.to_string(), path: path.to_string(), target: target.to_string(), message, ..Default::default() };
        self.errors.push(issue);
    }

    //------------------------------------------------------------------
    // [bong][2026-12-16] 대상 · 수정 제안이 있는 경고
    //------------------------------------------------------------------
    fn add_warning_full(&mut self, path: &str, code: &str, target: &str, message: String, suggestion: String) {
        let issue = Issue { code: code.to_string(), path: path.to_string(), target: target.to_string(), message, suggestion, ..Default::default() };
        self.warnings.push(issue);
    }

    //------------------------------------------------------------------
    // [bong][2026-12-16] 모든 항목에 안정 id 달기 (검사 마지막에 한 번)
    // => 같은 (code, 경로, 대상) 이 두 번 이상 나오면 두 번째부터 대상 뒤에 '\0#2' … 를 붙여 해시
    //    (검사 순서는 폴더 이름순으로 정해져 있어 회차가 바뀌어도 같은 id 가 나온다)
    //------------------------------------------------------------------
    fn assign_issue_ids(&mut self) {
        let mut seen: BTreeMap<String, usize> = BTreeMap::new(); // 기본 id → 지금까지 나온 횟수
        for issue in self.errors.iter_mut().chain(self.warnings.iter_mut()) {
            let base_id = make_issue_id(&issue.code, &issue.path, &issue.target);
            let count = seen.entry(base_id.clone()).or_insert(0);
            *count += 1;
            if *count == 1 {
                issue.issue_id = base_id;
            } else {
                // 같은 자리에서 같은 문제가 또 나옴 → 몇 번째인지로 구분
                let numbered_target = format!("{}\0#{}", issue.target, count);
                issue.issue_id = make_issue_id(&issue.code, &issue.path, &numbered_target);
            }
        }
    }

    //------------------------------------------------------------------
    // 코드별 경고 수
    //------------------------------------------------------------------
    pub fn warning_counts(&self) -> BTreeMap<String, usize> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for issue in &self.warnings {
            *counts.entry(issue.code.clone()).or_insert(0) += 1;
        }
        counts
    }

    //------------------------------------------------------------------
    // [bong][2026-12-16] 코드별 오류 수 (AR-002 — lint-okf 요약 표에 씀)
    //------------------------------------------------------------------
    pub fn error_counts(&self) -> BTreeMap<String, usize> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for issue in &self.errors {
            *counts.entry(issue.code.clone()).or_insert(0) += 1;
        }
        counts
    }

    //------------------------------------------------------------------
    // JSON 결과 (DLL · CLI)
    // -option : max_items = 경고를 몇 개까지 담을지 (usize::MAX = 전부)
    // [bong][2026-12-16] 항목에 issue_id · severity · target · suggestion, 오류장부를 썼으면 최상위 errorbook
    //------------------------------------------------------------------
    pub fn to_json(&self, max_items: usize) -> Value {
        // 1) 오류는 늘 전부
        let mut error_items: Vec<Value> = Vec::new();
        for issue in &self.errors {
            error_items.push(issue.to_json("error"));
        }
        // 2) 경고는 max_items 개까지
        let mut warning_items: Vec<Value> = Vec::new();
        for issue in self.warnings.iter().take(max_items) {
            warning_items.push(issue.to_json("warning"));
        }
        // 3) 결과
        let mut result = json!({
            "root": self.root,
            "okfb_version": env!("CARGO_PKG_VERSION"), // [bong][2026-12-16] 사용처가 새 규칙을 아는 판인지 보게
            "conformant": self.is_conformant(),
            "concepts": self.concept_count,
            "error_count": self.errors.len(),
            "warning_count": self.warnings.len(),
            "error_counts": self.error_counts(),
            "warning_counts": self.warning_counts(),
            "warnings_truncated": self.warnings.len() > max_items, // 경고가 잘렸는지
            "errors": error_items,
            "warnings": warning_items,
        });
        if let Some(errorbook) = &self.errorbook {
            result["errorbook"] = errorbook.clone();
        }
        result
    }

    //------------------------------------------------------------------
    // 사람이 읽는 요약 글
    //------------------------------------------------------------------
    pub fn to_text(&self, max_lines: usize) -> String {
        let mut lines: Vec<String> = Vec::new();
        let verdict = if self.is_conformant() { "적합" } else { "부적합" };
        lines.push(format!("*번들:{}", self.root));
        lines.push(format!(
            "*결과:{} (개념 {}개, 오류 {}개, 경고 {}개)",
            verdict,
            self.concept_count,
            self.errors.len(),
            self.warnings.len()
        ));
        for issue in &self.errors {
            lines.push(format!("  [error][{}] {} : {}", issue.code, issue.path, issue.message));
        }
        for (code, count) in self.warning_counts() {
            lines.push(format!("  [warn] {} : {}개", code, count));
        }
        for issue in self.warnings.iter().take(max_lines) {
            // [bong][2026-12-16] 수정 제안이 있으면 같은 줄 끝에 붙임
            let mut line = format!("    [{}] {} : {}", issue.code, issue.path, issue.message);
            if !issue.suggestion.is_empty() {
                line.push_str(&format!(" → 제안: {}", issue.suggestion));
            }
            lines.push(line);
        }
        if self.warnings.len() > max_lines {
            lines.push(format!("    … 경고 {}개 더", self.warnings.len() - max_lines));
        }
        // [bong][2026-12-16] 오류장부 요약
        if let Some(errorbook) = &self.errorbook {
            let summary = &errorbook["summary"];
            lines.push(format!(
                "*오류장부:{} (new {}, open {}, closed {})",
                value_text(errorbook.get("path")),
                summary["new"],
                summary["open"],
                summary["closed"]
            ));
        }
        lines.join("\n")
    }
}

//------------------------------------------------------------------
// 번들 검사 (진입점 — 기본 옵션)
// -in : root = 번들 루트, profile = 형식 프로필
// -out: Ok(ValidationReport)
//------------------------------------------------------------------
pub fn validate_bundle(root: &Path, profile: &FormatProfile) -> Result<ValidationReport, String> {
    validate_bundle_with(root, profile, &ValidateOptions::default())
}

//------------------------------------------------------------------
// [bong][2026-12-16] 번들 검사 (옵션 있음) — AR-002 규칙 4개 · 수정 제안 · 안정 id
// -in : root = 번들 루트, profile = 형식 프로필
// -option : options.status_trust_mismatch = stable 인데 verified 없음 규칙 켜기 (default=false)
// -out: Ok(ValidationReport)
//------------------------------------------------------------------
pub fn validate_bundle_with(root: &Path, profile: &FormatProfile, options: &ValidateOptions) -> Result<ValidationReport, String> {
    let bundle = load_bundle(root, profile)?;
    let mut report = ValidationReport { root: root.display().to_string(), concept_count: bundle.concepts.len(), ..Default::default() };
    let index_name = profile.reserved_files.index.name.clone();
    // [bong][2026-12-16] 끊긴 링크 수정 제안용 개념 이름표 (한 번만 만듦)
    let concept_keys = build_concept_keys(&bundle);

    // 1) 앞머리가 YAML 매핑으로 안 읽히는 .md — 적합성 오류 (§11.1-1)
    for (rel_path, error) in &bundle.parse_errors {
        report.add_error(rel_path, "frontmatter", format!("앞머리를 YAML 매핑으로 읽을 수 없음 ({})", error));
    }
    // 2) 예약 파일 형식 (§11.1-2)
    for rel_path in &bundle.reserved_files {
        if rel_path.ends_with(&index_name) {
            check_index_file(&bundle, rel_path, profile, &concept_keys, &mut report);
        } else {
            check_log_file(&bundle, rel_path, &mut report);
        }
    }
    // 3) 번들 정보 (§8.1 SHOULD)
    check_bundle_metadata(&bundle, profile, &mut report);
    // 4) type 없는 .md — 개념 아님 (§3.2-2)
    for rel_path in &bundle.non_concepts {
        report.add_warning(rel_path, "not_concept", "type 이 없어 개념이 아님 (README · AGENTS 라면 정상)".to_string());
    }
    // 5) 개념마다
    for concept in &bundle.concepts {
        check_concept(&bundle, concept, profile, options, &concept_keys, &mut report);
    }
    // 6) [bong][2026-12-16] 번들 전체를 봐야 하는 규칙 — 고아 개념 · 제목 중복
    check_orphans(&bundle, profile, &mut report);
    check_duplicate_titles(&bundle, &mut report);
    // 7) [bong][2026-12-16] 모든 항목에 안정 id
    report.assign_issue_ids();
    Ok(report)
}

//######################################################################################################
// [bong][2026-12-16] 끊긴 링크 수정 제안 (AR-002 결정 5)
//######################################################################################################

//------------------------------------------------------------------
// 비교용 이름 정규화 => NFC → 소문자 → 공백 · '-' · '_' · '·' 지움
// -in : text = '출장비 규정'
// -out: String = '출장비규정'
//------------------------------------------------------------------
pub fn match_key(text: &str) -> String {
    let normalized = nfc(text).to_lowercase();
    let mut key = String::new();
    for ch in normalized.chars() {
        let is_ignored = ch.is_whitespace() || ch == '-' || ch == '_' || ch == '·';
        if is_ignored {
            continue; // 비교에서 무시하는 글자
        }
        key.push(ch);
    }
    key
}

//------------------------------------------------------------------
// 번들 안 경로 → 파일 이름 줄기 ('notes/출장비-규정@2012-01-01.md' → '출장비-규정@2012-01-01')
//------------------------------------------------------------------
fn file_stem_of(rel_path: &str) -> String {
    let file_name = rel_path.rsplit('/').next().unwrap_or("");
    let stem = file_name.strip_suffix(".md").unwrap_or(file_name);
    stem.to_string()
}

//------------------------------------------------------------------
// 개념 하나의 비교 이름들 (경로 · 이름표)
//------------------------------------------------------------------
#[derive(Debug, Clone, Default)]
pub struct ConceptKey {
    pub rel_path: String,  // 'notes/출장비-규정.md'
    pub keys: Vec<String>, // 파일 이름 줄기 · '@판' 뺀 줄기 · title 의 정규화 값 (중복 없이)
}

//------------------------------------------------------------------
// 이름 하나를 정규화해 목록에 (비었거나 이미 있으면 넣지 않음)
//------------------------------------------------------------------
fn push_key(keys: &mut Vec<String>, text: &str) {
    let key = match_key(text);
    if key.is_empty() || keys.contains(&key) {
        return;
    }
    keys.push(key);
}

//------------------------------------------------------------------
// 번들의 모든 개념 이름표 만들기
// -out: Vec<ConceptKey>
//------------------------------------------------------------------
fn build_concept_keys(bundle: &Bundle) -> Vec<ConceptKey> {
    let mut concept_keys: Vec<ConceptKey> = Vec::new();
    for concept in &bundle.concepts {
        let mut keys: Vec<String> = Vec::new();
        let stem = file_stem_of(&concept.rel_path);
        push_key(&mut keys, &stem); // 1) 파일 이름 줄기
        if let Some(position) = stem.find('@') {
            push_key(&mut keys, &stem[..position]); // 2) '이름@시행일' 이면 '이름' 만
        }
        push_key(&mut keys, &value_text(concept.meta.get("title"))); // 3) title
        concept_keys.push(ConceptKey { rel_path: concept.rel_path.clone(), keys });
    }
    concept_keys
}

//------------------------------------------------------------------
// 편집 거리 (Levenshtein, 글자 단위) — limit 를 넘으면 limit+1 을 돌려 일찍 끝냄
// -in : left = '출장비규정', right = '출장비규칙', limit = 2
// -out: usize = 1
//------------------------------------------------------------------
pub fn edit_distance(left: &str, right: &str, limit: usize) -> usize {
    let left_chars: Vec<char> = left.chars().collect();
    let right_chars: Vec<char> = right.chars().collect();
    // 길이 차이만으로 이미 limit 를 넘으면 계산하지 않음
    let length_gap = left_chars.len().abs_diff(right_chars.len());
    if length_gap > limit {
        return limit + 1;
    }
    // 한 줄씩 갱신하는 동적 계획법 (previous = 윗줄, current = 지금 줄)
    let mut previous: Vec<usize> = (0..=right_chars.len()).collect();
    for (left_index, left_char) in left_chars.iter().enumerate() {
        let mut current: Vec<usize> = vec![left_index + 1];
        let mut row_minimum = left_index + 1;
        for (right_index, right_char) in right_chars.iter().enumerate() {
            let substitution_cost = if left_char == right_char { 0 } else { 1 };
            let by_substitution = previous[right_index] + substitution_cost; // 바꾸기
            let by_insertion = current[right_index] + 1;                     // 넣기
            let by_deletion = previous[right_index + 1] + 1;                 // 지우기
            let best = by_substitution.min(by_insertion).min(by_deletion);
            current.push(best);
            row_minimum = row_minimum.min(best);
        }
        if row_minimum > limit {
            return limit + 1; // 이 줄의 최솟값이 이미 limit 를 넘음 → 더 볼 필요 없음
        }
        previous = current;
    }
    previous[right_chars.len()]
}

//------------------------------------------------------------------
// 끊긴 링크 대상에 맞는 개념 찾기 => 후보가 딱 하나일 때만 제안
// -in : target = 'notes/출장비규정.md' (번들 안 경로)
// -in : concept_keys = build_concept_keys 결과
// -out: String = '/notes/출장비-규정.md' (제안 없으면 '')
//------------------------------------------------------------------
pub fn suggest_target(target: &str, concept_keys: &[ConceptKey]) -> String {
    // 1) 대상 이름 정규화 ('@판' 이 있으면 뗀 이름도 같이 봄)
    let target_stem = file_stem_of(target);
    let mut target_keys: Vec<String> = Vec::new();
    push_key(&mut target_keys, &target_stem);
    if let Some(position) = target_stem.find('@') {
        push_key(&mut target_keys, &target_stem[..position]);
    }
    if target_keys.is_empty() {
        return String::new();
    }

    // 2) 정규화 이름이 같은 개념 모으기
    let mut exact_matches: Vec<String> = Vec::new();
    for concept_key in concept_keys {
        let mut is_match = false;
        for key in &concept_key.keys {
            if target_keys.contains(key) {
                is_match = true;
            }
        }
        if is_match && !exact_matches.contains(&concept_key.rel_path) {
            exact_matches.push(concept_key.rel_path.clone());
        }
    }
    //-------------------------------------------------------------------
    if exact_matches.len() == 1 {
        return format!("/{}", exact_matches[0]);
    }
    //-------------------------------------------------------------------
    if exact_matches.len() > 1 {
        return String::new(); // 같은 이름이 둘 이상 → 어느 것인지 모름, 제안 안 함
    }

    // 3) 편집 거리 ≤ 2 인 개념 모으기
    let mut near_matches: Vec<String> = Vec::new();
    for concept_key in concept_keys {
        let mut is_near = false;
        for key in &concept_key.keys {
            for target_key in &target_keys {
                // 아주 짧은 이름은 거리 2 안에 엉뚱한 것이 많이 걸리므로 4자 이상만
                let is_long_enough = key.chars().count() >= MIN_FUZZY_CHARS && target_key.chars().count() >= MIN_FUZZY_CHARS;
                if is_long_enough && edit_distance(key, target_key, MAX_SUGGEST_DISTANCE) <= MAX_SUGGEST_DISTANCE {
                    is_near = true;
                }
            }
        }
        if is_near && !near_matches.contains(&concept_key.rel_path) {
            near_matches.push(concept_key.rel_path.clone());
        }
    }
    if near_matches.len() == 1 {
        return format!("/{}", near_matches[0]);
    }
    String::new()
}

//######################################################################################################
// [bong][2026-12-16] 번들 전체 규칙 (AR-002)
//######################################################################################################

//------------------------------------------------------------------
// 고아 개념 (orphan_concept) — 들어오는 링크가 하나도 없는 개념
// => 들어오는 링크 = 다른 개념 본문 링크 + 모든 index.md 목록 링크 + 다른 개념의 경로 필드(sources[].resource 등)
//    (경로 필드도 세는 까닭: sources/ 의 원본 개념은 본문 링크가 아니라 sources[].resource 로만 가리켜짐)
//------------------------------------------------------------------
fn check_orphans(bundle: &Bundle, profile: &FormatProfile, report: &mut ValidationReport) {
    let mut linked: BTreeSet<String> = BTreeSet::new(); // 들어오는 링크가 있는 번들 안 경로

    // 1) 개념 본문 링크 · 경로 필드 (자기 자신을 가리키는 것은 세지 않음)
    for concept in &bundle.concepts {
        let mut targets: Vec<String> = concept.body_link_targets(profile);
        for (_, field_target) in field_targets_of(concept, profile) {
            targets.push(field_target);
        }
        for target in targets {
            if target != concept.rel_path {
                linked.insert(target);
            }
        }
    }
    // 2) index.md 목록 링크
    let index_name = profile.reserved_files.index.name.clone();
    for rel_path in &bundle.reserved_files {
        if !rel_path.ends_with(&index_name) {
            continue; // log.md 는 목차가 아님
        }
        let text = read_text(&bundle.root.join(rel_path)).unwrap_or_default();
        for captures in MARKDOWN_LINK.captures_iter(&text) {
            let raw_target = link_target_of(&captures);
            if let Some(target) = resolve_bundle_path(&raw_target, rel_path, profile) {
                linked.insert(target);
            }
        }
    }
    // 3) 들어오는 링크가 없는 개념
    for concept in &bundle.concepts {
        if !linked.contains(&concept.rel_path) {
            report.add_warning(&concept.rel_path, "orphan_concept", "들어오는 링크가 없음 (어느 개념 본문 · index.md 목록에도 없음)".to_string());
        }
    }
}

//------------------------------------------------------------------
// 제목 비교용 정규화 => NFC → 앞뒤 공백 제거 → 연속 공백 하나로
//------------------------------------------------------------------
fn title_key(title: &str) -> String {
    let normalized = nfc(title);
    let collapsed = collapse_spaces(&normalized);
    collapsed.trim().to_string()
}

//------------------------------------------------------------------
// 제목 중복 (duplicate_title) — 같은 폴더 안에서 정규화한 title 이 같은 개념이 둘 이상
// => 같은 폴더로 범위를 좁힌 까닭: '목적' · '부칙' 같은 조항 제목은 규정마다(폴더마다) 있는 게 정상
//    항목은 개념마다 하나씩, message 에 상대 경로 목록
//------------------------------------------------------------------
fn check_duplicate_titles(bundle: &Bundle, report: &mut ValidationReport) {
    // 1) (폴더, 정규화 제목) → 개념 경로들
    let mut groups: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for concept in &bundle.concepts {
        let title = title_key(&value_text(concept.meta.get("title")));
        if title.is_empty() {
            continue; // title 없음은 no_title 규칙이 잡음
        }
        let folder = match concept.rel_path.rfind('/') {
            Some(position) => concept.rel_path[..position].to_string(),
            None => String::new(),
        };
        groups.entry((folder, title)).or_default().push(concept.rel_path.clone());
    }
    // 2) 둘 이상인 묶음 → 개념마다 경고 (검사 순서를 개념 순서로 맞추려고 개념을 다시 돎)
    for concept in &bundle.concepts {
        for ((_, title), paths) in &groups {
            if paths.len() < 2 || !paths.contains(&concept.rel_path) {
                continue;
            }
            let mut others: Vec<String> = Vec::new();
            for path in paths {
                if path != &concept.rel_path {
                    others.push(path.clone());
                }
            }
            let message = format!("title '{}' 이 같은 폴더의 다른 개념과 같음: {}", title, others.join(", "));
            report.add_warning_full(&concept.rel_path, "duplicate_title", title, message, String::new());
        }
    }
}

//------------------------------------------------------------------
// 빈 본문인지 (empty_body) => 앞머리 · '#' 제목 줄 · 각주 정의 줄 · 공백을 빼면 글자 0
// -in : body = '\n# 빈 개념\n\n'
// -out: bool = true
//------------------------------------------------------------------
pub fn is_empty_body(body: &str) -> bool {
    for line in body.split('\n') {
        let trimmed = line.trim();
        let is_heading = trimmed.starts_with('#');
        let is_footnote_definition = FOOTNOTE_DEFINITION.is_match(trimmed);
        if trimmed.is_empty() || is_heading || is_footnote_definition {
            continue; // 내용으로 치지 않는 줄
        }
        return false; // 내용이 있는 줄이 하나라도 있음
    }
    true
}

//------------------------------------------------------------------
// index.md 검사 (§8) => 하위 폴더 index.md 는 앞머리 없음, 본문에 섹션 제목이 하나 이상
//------------------------------------------------------------------
fn check_index_file(bundle: &Bundle, rel_path: &str, profile: &FormatProfile, concept_keys: &[ConceptKey], report: &mut ValidationReport) {
    let text = match read_text(&bundle.root.join(rel_path)) {
        Ok(text) => text,
        Err(error) => {
            report.add_error(rel_path, "index_frontmatter", error);
            return;
        }
    };
    let (meta, body, error) = split_frontmatter(&text);
    let is_root_index = rel_path == profile.reserved_files.index.name;
    //-------------------------------------------------------------------
    if !error.is_empty() {
        report.add_error(rel_path, "index_frontmatter", format!("앞머리를 읽을 수 없음 ({})", error));
        return;
    }
    //-------------------------------------------------------------------
    if meta.is_some() && !is_root_index {
        report.add_error(rel_path, "index_frontmatter", "하위 폴더 index.md 에는 앞머리가 없어야 함 (§8)".to_string());
    }
    if !SECTION_HEADING.is_match(&body) {
        report.add_error(rel_path, "index_sections", "본문에 섹션 제목이 없음 (§8)".to_string());
    }
    // 항목 링크가 깨졌는지 (경고)
    for captures in MARKDOWN_LINK.captures_iter(&body) {
        let raw_target = link_target_of(&captures);
        let target = match resolve_bundle_path(&raw_target, rel_path, profile) {
            Some(target) => target,
            None => continue,
        };
        if !bundle.root.join(&target).exists() {
            // [bong][2026-12-16] 대상(링크 원문) · 수정 제안 추가 (AR-002)
            let suggestion = suggest_target(&target, concept_keys);
            report.add_warning_full(rel_path, "index_broken_link", &raw_target, format!("목록 링크 대상 없음: {}", raw_target), suggestion);
        }
    }
}

//------------------------------------------------------------------
// log.md 검사 (§9) => 앞머리 없음, 날짜 제목 YYYY-MM-DD, 최근 날짜가 위
//------------------------------------------------------------------
fn check_log_file(bundle: &Bundle, rel_path: &str, report: &mut ValidationReport) {
    let text = read_text(&bundle.root.join(rel_path)).unwrap_or_default();
    let (meta, body, error) = split_frontmatter(&text);
    if meta.is_some() || !error.is_empty() {
        report.add_error(rel_path, "log_frontmatter", "log.md 에는 앞머리가 없어야 함 (§9)".to_string());
    }
    let mut previous_date: Option<String> = None;
    for line in body.split('\n') {
        if !line.starts_with("## ") {
            continue;
        }
        let current_date = match LOG_DATE_HEADING.captures(line) {
            Some(captures) => captures[1].to_string(),
            None => {
                report.add_error_target(rel_path, "log_date", line.trim(), format!("날짜 제목이 YYYY-MM-DD 가 아님: {}", line.trim()));
                continue;
            }
        };
        if let Some(previous) = &previous_date {
            if &current_date > previous {
                report.add_error_target(rel_path, "log_order", &current_date, format!("최근 날짜가 위에 와야 함: {} 다음 {}", previous, current_date));
            }
        }
        previous_date = Some(current_date);
    }
}

//------------------------------------------------------------------
// 번들 정보 검사 (§8.1, §12)
//------------------------------------------------------------------
fn check_bundle_metadata(bundle: &Bundle, profile: &FormatProfile, report: &mut ValidationReport) {
    let index_name = profile.reserved_files.index.name.clone();
    if !bundle.reserved_files.contains(&index_name) {
        report.add_warning(&index_name, "no_root_index", "루트 index.md 가 없음 (okf_version 을 밝히는 곳, §8.1 SHOULD)".to_string());
        return;
    }
    let version = bundle.okf_version();
    if version.is_empty() {
        report.add_warning(&index_name, "no_version", "루트 index.md 에 okf_version 이 없음".to_string());
    } else if version != profile.okf_version {
        report.add_warning(&index_name, "unknown_version", format!("검사 형식 판 {} 와 번들 판 {} 이 다름 (§12)", profile.okf_version, version));
    }
}

//------------------------------------------------------------------
// verified 항목 중 by · at 이 다 있는 것 (§5.3)
// -out: (전체 항목 수, 쓸 수 있는 항목들)
//------------------------------------------------------------------
fn verified_events(meta: &Map<String, Value>) -> (usize, Vec<Map<String, Value>>) {
    let raw_list: Vec<Value> = match meta.get("verified") {
        Some(Value::Object(single)) => vec![Value::Object(single.clone())],
        Some(Value::Array(list)) => list.clone(),
        _ => Vec::new(),
    };
    let mut events: Vec<Map<String, Value>> = Vec::new();
    for item in &raw_list {
        if let Value::Object(event) = item {
            let has_by = !value_text(event.get("by")).is_empty();
            let has_at = !value_text(event.get("at")).is_empty();
            if has_by && has_at {
                events.push(event.clone());
            }
        }
    }
    (raw_list.len(), events)
}

//------------------------------------------------------------------
// sources 목록 (매핑 하나면 한 개짜리 목록)
//------------------------------------------------------------------
fn sources_of(meta: &Map<String, Value>) -> Option<Vec<Value>> {
    match meta.get("sources") {
        Some(Value::Object(single)) => Some(vec![Value::Object(single.clone())]),
        Some(Value::Array(list)) => Some(list.clone()),
        _ => None,
    }
}

//------------------------------------------------------------------
// 개념 하나 검사 (빌더 규칙 — 모두 경고)
//------------------------------------------------------------------
// [bong][2026-12-16] options · concept_keys 인자 추가 (AR-002 — empty_body · status_trust_mismatch · 수정 제안)
fn check_concept(
    bundle: &Bundle,
    concept: &Concept,
    profile: &FormatProfile,
    options: &ValidateOptions,
    concept_keys: &[ConceptKey],
    report: &mut ValidationReport,
) {
    let path = concept.rel_path.as_str();
    let meta = &concept.meta;

    // 1) 이름 규칙
    check_file_name(path, report);
    // 2) 권장 키
    if value_text(meta.get("title")).is_empty() {
        report.add_warning(path, "no_title", "title 이 없음".to_string());
    }
    if value_text(meta.get("description")).is_empty() {
        report.add_warning(path, "no_description", "description 이 없음".to_string());
    }
    // 3) 수명 주기 (§5.4)
    let status = concept.status(profile);
    if !profile.concept.status_values.contains(&status) {
        report.add_warning_full(path, "unknown_status", &status, format!("모르는 status 값 {} — 현재 지식에서 빠짐", status), String::new());
    }
    let superseded_by = value_text(meta.get("superseded_by"));
    if !superseded_by.is_empty() && status != "deprecated" {
        report.add_warning(path, "superseded_not_deprecated", "superseded_by 가 있는데 status 가 deprecated 가 아님".to_string());
    }
    // 4) 시각 값
    check_timestamps(concept, profile, report);
    // 5) 신뢰 (§5.2)
    if let Some(Value::Object(generated)) = meta.get("generated") {
        if value_text(generated.get("by")).is_empty() {
            report.add_warning(path, "generated_no_by", "generated 에 by 가 없음".to_string());
        }
    }
    let (raw_count, events) = verified_events(meta);
    if raw_count != events.len() {
        report.add_warning(path, "verified_incomplete", "verified 항목에 by 또는 at 이 빠진 것이 있음 (무시됨)".to_string());
    }
    // [bong][2026-12-16] status 는 stable 인데 verified 기록이 하나도 없음 (기본 꺼짐, AR-002)
    if options.status_trust_mismatch && status == "stable" && events.is_empty() {
        report.add_warning(path, "status_trust_mismatch", "status 가 stable 인데 verified 기록이 없음".to_string());
    }
    // 6) 출처 · 각주
    check_sources(concept, report);
    // 7) 링크 · 경로 필드
    check_links(bundle, concept, profile, concept_keys, report);
    // 8) 낡음
    if is_stale(meta) {
        report.add_warning(path, "stale", "stale_after 가 지남 — 다시 확인 필요".to_string());
    }
    // 9) [bong][2026-12-16] 빈 본문 (AR-002)
    if is_empty_body(&concept.body) {
        report.add_warning(path, "empty_body", "본문에 제목 · 각주 말고 내용이 없음".to_string());
    }
}

//------------------------------------------------------------------
// 파일 이름 규칙 검사
//------------------------------------------------------------------
fn check_file_name(path: &str, report: &mut ValidationReport) {
    let file_name = path.rsplit('/').next().unwrap_or("");
    let file_stem = file_name.strip_suffix(".md").unwrap_or(file_name);
    if nfc(path) != path {
        report.add_warning(path, "name_not_nfc", "파일 이름이 NFC 가 아님".to_string());
    }
    for forbidden in FORBIDDEN_SLUG_CHARS.chars() {
        if file_stem.contains(forbidden) {
            report.add_warning(path, "name_forbidden_char", format!("파일 이름에 금지 문자 '{}'", forbidden));
            break;
        }
    }
    if WHITESPACE.is_match(file_stem) {
        report.add_warning(path, "name_space", "파일 이름에 공백 (- 로 바꿔야 함)".to_string());
    }
    let stem_length = char_len(file_stem);
    if stem_length > MAX_SLUG_CHARS + 1 + SLUG_HASH_CHARS {
        report.add_warning(path, "name_too_long", format!("파일 이름이 너무 김 ({}자)", stem_length));
    }
}

//------------------------------------------------------------------
// 시각 값 검사 (§5) — generated.at · verified[].at · 시각 키 · sources[].last_modified
//------------------------------------------------------------------
fn check_timestamps(concept: &Concept, profile: &FormatProfile, report: &mut ValidationReport) {
    let meta = &concept.meta;
    let mut values: Vec<(String, String)> = Vec::new();
    if let Some(Value::Object(generated)) = meta.get("generated") {
        if let Some(at) = generated.get("at") {
            if !at.is_null() {
                values.push(("generated.at".to_string(), value_text(Some(at))));
            }
        }
    }
    let (_, events) = verified_events(meta);
    for event in &events {
        values.push(("verified[].at".to_string(), value_text(event.get("at"))));
    }
    for key in &profile.concept.timestamp_keys {
        if let Some(value) = meta.get(key) {
            if !value.is_null() {
                values.push((key.clone(), value_text(Some(value))));
            }
        }
    }
    if let Some(sources) = sources_of(meta) {
        for source in &sources {
            if let Value::Object(source) = source {
                if let Some(value) = source.get("last_modified") {
                    if !value.is_null() {
                        values.push(("sources[].last_modified".to_string(), value_text(Some(value))));
                    }
                }
            }
        }
    }
    for (key, value) in values {
        if parse_timestamp(&value).is_none() {
            report.add_warning_full(&concept.rel_path, "bad_timestamp", &key, format!("{} 를 RFC 3339 로 읽을 수 없음: {}", key, value), String::new());
        }
    }
}

//------------------------------------------------------------------
// stale_after 가 지났는지 (못 읽는 값은 절대 신선하지 않음)
//------------------------------------------------------------------
fn is_stale(meta: &Map<String, Value>) -> bool {
    let raw_value = value_text(meta.get("stale_after"));
    if raw_value.trim().is_empty() {
        return false;
    }
    match parse_timestamp(&raw_value) {
        None => true,
        Some(stale_after) => Utc::now().fixed_offset() >= stale_after,
    }
}

//------------------------------------------------------------------
// 본문 각주 참조 id 들 ([^s1] — 뒤에 ':' 가 오면 정의라 뺌)
//------------------------------------------------------------------
fn footnote_references(body: &str) -> BTreeSet<String> {
    let mut ids: BTreeSet<String> = BTreeSet::new();
    for captures in FOOTNOTE_REFERENCE.captures_iter(body) {
        let whole = captures.get(0).unwrap();
        let is_definition = body[whole.end()..].starts_with(':');
        if is_definition {
            continue;
        }
        ids.insert(captures[1].to_string());
    }
    ids
}

//------------------------------------------------------------------
// 출처 · 각주 검사
//------------------------------------------------------------------
fn check_sources(concept: &Concept, report: &mut ValidationReport) {
    let path = concept.rel_path.as_str();
    let mut source_ids: BTreeSet<String> = BTreeSet::new();
    match sources_of(&concept.meta) {
        Some(sources) if !sources.is_empty() => {
            for source in &sources {
                let source_map = match source {
                    Value::Object(map) => map,
                    _ => {
                        report.add_warning(path, "source_no_resource", "sources 항목에 resource 가 없음 (v0.3 필수)".to_string());
                        continue;
                    }
                };
                if value_text(source_map.get("resource")).is_empty() {
                    report.add_warning(path, "source_no_resource", "sources 항목에 resource 가 없음 (v0.3 필수)".to_string());
                    continue;
                }
                let source_id = value_text(source_map.get("id"));
                if !source_id.is_empty() {
                    source_ids.insert(source_id);
                }
            }
        }
        _ => report.add_warning(path, "no_sources", "출처(sources)가 없음".to_string()),
    }
    let defined_ids: BTreeSet<String> = FOOTNOTE_DEFINITION.captures_iter(&concept.body).map(|captures| captures[1].to_string()).collect();
    for footnote_id in footnote_references(&concept.body) {
        if !defined_ids.contains(&footnote_id) {
            report.add_warning_full(path, "footnote_undefined", &footnote_id, format!("각주 [^{}] 정의가 본문에 없음", footnote_id), String::new());
        }
        if !source_ids.contains(&footnote_id) {
            report.add_warning_full(path, "footnote_not_source", &footnote_id, format!("각주 [^{}] 와 같은 id 의 sources 항목이 없음", footnote_id), String::new());
        }
    }
}

//------------------------------------------------------------------
// [bong][2026-12-16] 경로 필드 대상들 (최상위 path_keys + sources[].resource) — check_links 에서 떼어 냄
// => 고아 판정(check_orphans)에서도 같은 목록을 써서 들어오는 링크로 친다
// -out: Vec<(키 이름, 번들 안 경로)>
//------------------------------------------------------------------
fn field_targets_of(concept: &Concept, profile: &FormatProfile) -> Vec<(String, String)> {
    let path = concept.rel_path.as_str();
    let mut field_targets: Vec<(String, String)> = Vec::new();
    // 1) 최상위 경로 키
    for key in &profile.concept.path_keys {
        if let Some(Value::String(value)) = concept.meta.get(key) {
            if let Some(resolved) = resolve_bundle_path(value, path, profile) {
                field_targets.push((key.clone(), resolved));
            }
        }
    }
    // 2) sources[].resource
    if let Some(sources) = sources_of(&concept.meta) {
        for source in &sources {
            if let Value::Object(source) = source {
                if let Some(Value::String(resource)) = source.get("resource") {
                    if let Some(resolved) = resolve_bundle_path(resource, path, profile) {
                        field_targets.push(("sources[].resource".to_string(), resolved));
                    }
                }
            }
        }
    }
    field_targets
}

//------------------------------------------------------------------
// 링크 · 경로 필드 대상 검사 (깨진 링크는 적합성 오류가 아님 — 경고만)
// [bong][2026-12-16] 항목에 target(대상 경로) · suggestion(이름이 비슷한 유일한 개념) 추가 (AR-002)
//------------------------------------------------------------------
fn check_links(bundle: &Bundle, concept: &Concept, profile: &FormatProfile, concept_keys: &[ConceptKey], report: &mut ValidationReport) {
    let path = concept.rel_path.as_str();
    // 1) 본문 링크
    for target in concept.body_link_targets(profile) {
        if !bundle.root.join(&target).exists() {
            let suggestion = suggest_target(&target, concept_keys);
            let target_text = format!("/{}", target);
            report.add_warning_full(path, "broken_link", &target_text, format!("링크 대상 없음: {}", target_text), suggestion);
        }
    }
    // 2) 경로 필드 (최상위 + sources[].resource)
    for (key, target) in field_targets_of(concept, profile) {
        if !bundle.root.join(&target).exists() {
            let target_text = format!("{}:/{}", key, target);
            report.add_warning_full(path, "broken_path_field", &target_text, format!("{} 대상 없음: /{}", key, target), String::new());
        }
    }
}
