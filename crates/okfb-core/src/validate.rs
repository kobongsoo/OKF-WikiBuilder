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
use crate::text::{char_len, nfc, MAX_SLUG_CHARS, SLUG_HASH_CHARS, FORBIDDEN_SLUG_CHARS};

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
static LOG_DATE_HEADING: Lazy<Regex> = Lazy::new(|| Regex::new(r"^##\s+(\d{4}-\d{2}-\d{2})\s*$").unwrap()); // log.md 날짜 제목
static FOOTNOTE_REFERENCE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\[\^([^\]\s]+)\]").unwrap()); // [^s1] (뒤 ':' 는 손으로 거름)
static FOOTNOTE_DEFINITION: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?m)^\[\^([^\]\s]+)\]:").unwrap()); // [^s1]: …
static SECTION_HEADING: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?m)^#{1,6}\s+\S").unwrap());
static DATE_ONLY: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").unwrap());
static WHITESPACE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s").unwrap());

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
// 검사 결과
//######################################################################################################
#[derive(Debug, Default)]
pub struct ValidationReport {
    pub root: String,                         // 번들 루트
    pub errors: Vec<(String, String, String)>,   // (경로, 코드, 설명) — 적합성 위반
    pub warnings: Vec<(String, String, String)>, // (경로, 코드, 설명) — 고칠 것
    pub concept_count: usize,                 // 개념 수
}

impl ValidationReport {
    pub fn is_conformant(&self) -> bool {
        self.errors.is_empty()
    }
    fn add_error(&mut self, path: &str, code: &str, message: String) {
        self.errors.push((path.to_string(), code.to_string(), message));
    }
    fn add_warning(&mut self, path: &str, code: &str, message: String) {
        self.warnings.push((path.to_string(), code.to_string(), message));
    }

    //------------------------------------------------------------------
    // 코드별 경고 수
    //------------------------------------------------------------------
    pub fn warning_counts(&self) -> BTreeMap<String, usize> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for (_, code, _) in &self.warnings {
            *counts.entry(code.clone()).or_insert(0) += 1;
        }
        counts
    }

    //------------------------------------------------------------------
    // JSON 결과 (DLL · CLI)
    // -option : max_items = 경고를 몇 개까지 담을지
    //------------------------------------------------------------------
    pub fn to_json(&self, max_items: usize) -> Value {
        let to_items = |list: &[(String, String, String)], limit: usize| -> Vec<Value> {
            list.iter().take(limit).map(|(path, code, message)| json!({"path": path, "code": code, "message": message})).collect()
        };
        json!({
            "root": self.root,
            "conformant": self.is_conformant(),
            "concepts": self.concept_count,
            "error_count": self.errors.len(),
            "warning_count": self.warnings.len(),
            "warning_counts": self.warning_counts(),
            "errors": to_items(&self.errors, usize::MAX),
            "warnings": to_items(&self.warnings, max_items),
        })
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
        for (path, code, message) in &self.errors {
            lines.push(format!("  [error][{}] {} : {}", code, path, message));
        }
        for (code, count) in self.warning_counts() {
            lines.push(format!("  [warn] {} : {}개", code, count));
        }
        for (path, code, message) in self.warnings.iter().take(max_lines) {
            lines.push(format!("    [{}] {} : {}", code, path, message));
        }
        if self.warnings.len() > max_lines {
            lines.push(format!("    … 경고 {}개 더", self.warnings.len() - max_lines));
        }
        lines.join("\n")
    }
}

//------------------------------------------------------------------
// 번들 검사 (진입점)
// -in : root = 번들 루트, profile = 형식 프로필
// -out: Ok(ValidationReport)
//------------------------------------------------------------------
pub fn validate_bundle(root: &Path, profile: &FormatProfile) -> Result<ValidationReport, String> {
    let bundle = load_bundle(root, profile)?;
    let mut report = ValidationReport { root: root.display().to_string(), concept_count: bundle.concepts.len(), ..Default::default() };
    let index_name = profile.reserved_files.index.name.clone();

    // 1) 앞머리가 YAML 매핑으로 안 읽히는 .md — 적합성 오류 (§11.1-1)
    for (rel_path, error) in &bundle.parse_errors {
        report.add_error(rel_path, "frontmatter", format!("앞머리를 YAML 매핑으로 읽을 수 없음 ({})", error));
    }
    // 2) 예약 파일 형식 (§11.1-2)
    for rel_path in &bundle.reserved_files {
        if rel_path.ends_with(&index_name) {
            check_index_file(&bundle, rel_path, profile, &mut report);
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
        check_concept(&bundle, concept, profile, &mut report);
    }
    Ok(report)
}

//------------------------------------------------------------------
// index.md 검사 (§8) => 하위 폴더 index.md 는 앞머리 없음, 본문에 섹션 제목이 하나 이상
//------------------------------------------------------------------
fn check_index_file(bundle: &Bundle, rel_path: &str, profile: &FormatProfile, report: &mut ValidationReport) {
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
            report.add_warning(rel_path, "index_broken_link", format!("목록 링크 대상 없음: {}", raw_target));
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
                report.add_error(rel_path, "log_date", format!("날짜 제목이 YYYY-MM-DD 가 아님: {}", line.trim()));
                continue;
            }
        };
        if let Some(previous) = &previous_date {
            if &current_date > previous {
                report.add_error(rel_path, "log_order", format!("최근 날짜가 위에 와야 함: {} 다음 {}", previous, current_date));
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
fn check_concept(bundle: &Bundle, concept: &Concept, profile: &FormatProfile, report: &mut ValidationReport) {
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
        report.add_warning(path, "unknown_status", format!("모르는 status 값 {} — 현재 지식에서 빠짐", status));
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
    // 6) 출처 · 각주
    check_sources(concept, report);
    // 7) 링크 · 경로 필드
    check_links(bundle, concept, profile, report);
    // 8) 낡음
    if is_stale(meta) {
        report.add_warning(path, "stale", "stale_after 가 지남 — 다시 확인 필요".to_string());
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
            report.add_warning(&concept.rel_path, "bad_timestamp", format!("{} 를 RFC 3339 로 읽을 수 없음: {}", key, value));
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
            report.add_warning(path, "footnote_undefined", format!("각주 [^{}] 정의가 본문에 없음", footnote_id));
        }
        if !source_ids.contains(&footnote_id) {
            report.add_warning(path, "footnote_not_source", format!("각주 [^{}] 와 같은 id 의 sources 항목이 없음", footnote_id));
        }
    }
}

//------------------------------------------------------------------
// 링크 · 경로 필드 대상 검사 (깨진 링크는 적합성 오류가 아님 — 경고만)
//------------------------------------------------------------------
fn check_links(bundle: &Bundle, concept: &Concept, profile: &FormatProfile, report: &mut ValidationReport) {
    let path = concept.rel_path.as_str();
    // 1) 본문 링크
    for target in concept.body_link_targets(profile) {
        if !bundle.root.join(&target).exists() {
            report.add_warning(path, "broken_link", format!("링크 대상 없음: /{}", target));
        }
    }
    // 2) 경로 필드 (최상위 + sources[].resource)
    let mut field_targets: Vec<(String, String)> = Vec::new();
    for key in &profile.concept.path_keys {
        if let Some(Value::String(value)) = concept.meta.get(key) {
            if let Some(resolved) = resolve_bundle_path(value, path, profile) {
                field_targets.push((key.clone(), resolved));
            }
        }
    }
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
    for (key, target) in field_targets {
        if !bundle.root.join(&target).exists() {
            report.add_warning(path, "broken_path_field", format!("{} 대상 없음: /{}", key, target));
        }
    }
}
