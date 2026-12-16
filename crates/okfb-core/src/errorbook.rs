//----------------------------------------------------------------------
// 오류장부(errorbook) — 번들 검사 결과를 회차마다 비교해 기록 (AgenticRAG AR-002 US2)
// - 위치 : 호출자가 준 경로 (AgenticRAG 기본 <번들>/.okf-lint/errorbook.yaml — '.' 폴더라 번들에 속하지 않음 §3.2)
// - 비교 : 지난 장부의 new · open 항목이
//          · 이번에도 있으면 open (first_seen 유지)
//          · 이번에 없으면 closed (이번 장부에 한 번만 남기고 다음 회차에 지움)
//          · 지난 장부에 없거나 closed 였으면 new (first_seen = 오늘)
// - 지난 장부가 깨졌으면 경고 한 줄 남기고 새로 시작 (검사는 실패시키지 않음)
// - 번들 파일은 절대 고치지 않는다 — 장부 파일 하나만 쓴다
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let mut report = validate_bundle_with(bundle, &profile, &options)?;
// update_errorbook(&mut report, Path::new("…/.okf-lint/errorbook.yaml"), bundle, "0.3", &now_iso())?;
// println!("{}", report.to_json(usize::MAX)); // 항목마다 status · first_seen · last_seen, 최상위 errorbook
//--------------------------------------------------------------------------------

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::model::value_text;
use crate::text::sha256_hex;
use crate::validate::{Issue, ValidationReport};
use crate::yaml::{dump_yaml, load_yaml_mapping};

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
pub const STATUS_NEW: &str = "new";       // 이번 회차에 처음 나옴
pub const STATUS_OPEN: &str = "open";     // 지난 회차에도 있었고 아직 남음
pub const STATUS_CLOSED: &str = "closed"; // 지난 회차에 있었는데 이번에 사라짐 (고쳐짐)
const LOCK_FILE_NAME: &str = "okf.lock.json"; // 번들 잠금 파일 (해시를 장부에 남겨 어느 빌드를 검사했는지 표시)

//------------------------------------------------------------------
// 지난 장부 읽기
// -in : errorbook_path = '…/.okf-lint/errorbook.yaml'
// -out: (issues:BTreeMap<issue_id, 항목 매핑>, warning:String) — 파일이 없으면 빈 목록 · 깨졌으면 경고 글
//------------------------------------------------------------------
fn load_previous(errorbook_path: &Path) -> (BTreeMap<String, Map<String, Value>>, String) {
    let mut previous: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    // 1) 파일이 없으면 첫 회차
    if !errorbook_path.exists() {
        return (previous, String::new());
    }
    // 2) 읽기
    let text = match fs::read_to_string(errorbook_path) {
        Ok(text) => text,
        Err(error) => return (previous, format!("지난 오류장부를 읽을 수 없어 새로 시작: {}", error)),
    };
    // 3) YAML 매핑으로 풀기
    let document = match load_yaml_mapping(&text) {
        Ok(Some(document)) => document,
        Ok(None) => return (previous, "지난 오류장부가 YAML 매핑이 아니어서 새로 시작".to_string()),
        Err(error) => return (previous, format!("지난 오류장부가 깨져 새로 시작: {}", error)),
    };
    // 4) issues 목록 → id 별 매핑
    let issues = match document.get("issues") {
        Some(Value::Array(issues)) => issues.clone(),
        Some(Value::Null) | None => Vec::new(),
        Some(_) => return (previous, "지난 오류장부의 issues 가 목록이 아니어서 새로 시작".to_string()),
    };
    for item in issues {
        if let Value::Object(issue) = item {
            let issue_id = value_text(issue.get("issue_id"));
            if !issue_id.is_empty() {
                previous.insert(issue_id, issue);
            }
        }
    }
    (previous, String::new())
}

//------------------------------------------------------------------
// 항목 하나를 장부 매핑으로
//------------------------------------------------------------------
fn issue_to_entry(issue: &Issue, severity: &str) -> Map<String, Value> {
    let mut entry = Map::new();
    entry.insert("issue_id".into(), json!(issue.issue_id));
    entry.insert("code".into(), json!(issue.code));
    entry.insert("severity".into(), json!(severity));
    entry.insert("path".into(), json!(issue.path));
    entry.insert("target".into(), json!(issue.target));
    entry.insert("message".into(), json!(issue.message));
    entry.insert("suggestion".into(), json!(issue.suggestion));
    entry.insert("first_seen".into(), json!(issue.first_seen));
    entry.insert("last_seen".into(), json!(issue.last_seen));
    entry.insert("status".into(), json!(issue.status));
    entry
}

//------------------------------------------------------------------
// 이번 항목에 상태 · 날짜 매기기 (지난 장부와 비교)
// -in : issue = 이번 항목 (status · first_seen · last_seen 을 채움)
// -in : previous = 지난 장부 항목들, today = '2026-12-16'
//------------------------------------------------------------------
fn mark_issue(issue: &mut Issue, previous: &BTreeMap<String, Map<String, Value>>, today: &str) {
    issue.last_seen = today.to_string();
    //-------------------------------------------------------------------
    // 지난 장부에 없음 → 새로 생김
    let previous_entry = match previous.get(&issue.issue_id) {
        Some(entry) => entry,
        None => {
            issue.status = STATUS_NEW.to_string();
            issue.first_seen = today.to_string();
            return;
        }
    };
    //-------------------------------------------------------------------
    // 지난 장부에서 closed 였는데 다시 나옴 → 새로 생긴 것으로 본다 (first_seen 도 오늘)
    let previous_status = value_text(previous_entry.get("status"));
    if previous_status == STATUS_CLOSED {
        issue.status = STATUS_NEW.to_string();
        issue.first_seen = today.to_string();
        return;
    }
    //-------------------------------------------------------------------
    // 지난 회차부터 남아 있음 → open, 처음 본 날짜 유지
    issue.status = STATUS_OPEN.to_string();
    let first_seen = value_text(previous_entry.get("first_seen"));
    if first_seen.is_empty() {
        issue.first_seen = today.to_string(); // 지난 장부에 날짜가 빠졌으면 오늘로
    } else {
        issue.first_seen = first_seen;
    }
}

//------------------------------------------------------------------
// 번들 잠금 파일 해시 (없으면 '')
//------------------------------------------------------------------
fn lock_hash(bundle_root: &Path) -> String {
    match fs::read(bundle_root.join(LOCK_FILE_NAME)) {
        Ok(bytes) => sha256_hex(&bytes),
        Err(_) => String::new(),
    }
}

//------------------------------------------------------------------
// 오류장부 비교 · 쓰기 (진입점)
// -in : report = validate_bundle_with 결과 (항목마다 status · first_seen · last_seen 을 채우고 report.errorbook 을 넣음)
// -in : errorbook_path = 장부 파일 경로 ('…/.okf-lint/errorbook.yaml', 폴더가 없으면 만듦)
// -in : bundle_root = 번들 루트, okf_version = '0.3', now = '2026-12-16T09:10:00+09:00'
// -out: Ok(()) | Err(장부를 쓸 수 없음)
//------------------------------------------------------------------
pub fn update_errorbook(report: &mut ValidationReport, errorbook_path: &Path, bundle_root: &Path, okf_version: &str, now: &str) -> Result<(), String> {
    // now 는 'YYYY-MM-DD…' 꼴이어야 함 (DLL 안에서 panic 하지 않게 assert 대신 오류로 돌려줌)
    let is_valid_now = now.len() >= 10 && now.is_char_boundary(10);
    if !is_valid_now {
        return Err(format!("now is wrong: {}", now));
    }
    let today: String = now[..10].to_string(); // 'YYYY-MM-DD'

    // 1) 지난 장부
    let (previous, load_warning) = load_previous(errorbook_path);

    // 2) 이번 항목에 상태 매기기 + 장부 항목 만들기
    let mut entries: Vec<Value> = Vec::new();
    let mut current_ids: Vec<String> = Vec::new();
    let mut new_count: usize = 0;
    let mut open_count: usize = 0;
    let mut by_code: BTreeMap<String, usize> = BTreeMap::new(); // 이번에 남은 항목의 코드별 수
    for (severity, issues) in [("error", &mut report.errors), ("warning", &mut report.warnings)] {
        for issue in issues.iter_mut() {
            mark_issue(issue, &previous, &today);
            if issue.status == STATUS_NEW {
                new_count += 1;
            } else {
                open_count += 1;
            }
            *by_code.entry(issue.code.clone()).or_insert(0) += 1;
            current_ids.push(issue.issue_id.clone());
            entries.push(Value::Object(issue_to_entry(issue, severity)));
        }
    }

    // 3) 지난 장부의 new · open 가운데 이번에 없는 것 → closed (이번 장부에 한 번만 남김)
    let mut closed_entries: Vec<Value> = Vec::new();
    for (issue_id, previous_entry) in &previous {
        let previous_status = value_text(previous_entry.get("status"));
        let was_active = previous_status == STATUS_NEW || previous_status == STATUS_OPEN;
        let still_present = current_ids.contains(issue_id);
        if !was_active || still_present {
            continue;
        }
        let mut closed_entry = previous_entry.clone();
        closed_entry.insert("status".into(), json!(STATUS_CLOSED)); // last_seen 은 마지막으로 본 날 그대로
        closed_entries.push(Value::Object(closed_entry));
    }
    let closed_count = closed_entries.len();

    // 4) 요약
    let summary = json!({"new": new_count, "open": open_count, "closed": closed_count, "by_code": by_code});

    // 5) 장부 글 만들기 (YAML)
    let mut all_entries: Vec<Value> = entries;
    all_entries.extend(closed_entries.iter().cloned());
    let mut document = Map::new();
    document.insert("bundle_root".into(), json!(report.root));
    document.insert("okfb_version".into(), json!(env!("CARGO_PKG_VERSION")));
    document.insert("okf_version".into(), json!(okf_version));
    document.insert("bundle_lock_hash".into(), json!(lock_hash(bundle_root)));
    document.insert("generated_at".into(), json!(now));
    document.insert("summary".into(), summary.clone());
    document.insert("issues".into(), Value::Array(all_entries));
    let text = dump_yaml(&document);

    // 6) 쓰기 (폴더가 없으면 만듦)
    if let Some(parent) = errorbook_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|error| format!("오류장부 폴더를 쓸 수 없음 ({}): {}", parent.display(), error))?;
        }
    }
    fs::write(errorbook_path, text).map_err(|error| format!("오류장부를 쓸 수 없음 ({}): {}", errorbook_path.display(), error))?;

    // 7) 결과 JSON 에 실을 요약
    report.errorbook = Some(json!({
        "path": errorbook_path.display().to_string(),
        "summary": summary,
        "closed": closed_entries,
        "warning": load_warning,
    }));
    Ok(())
}

//######################################################################################################
// 점검 옵션 · 실행 (CLI okfb validate 와 DLL okfb_validate_ex 가 같은 함수를 써서 결과가 같게)
//######################################################################################################
pub const DEFAULT_MAX_WARNINGS: usize = 200; // 기존 okfb_validate 와 같은 경고 개수 한도

#[derive(Debug, Clone, Default)]
pub struct LintOptions {
    pub all_warnings: bool,                          // true 면 경고를 200개에서 자르지 않음 (default=false)
    pub errorbook: String,                           // 오류장부 경로 ('' 이면 장부를 안 씀)
    pub rules: crate::validate::ValidateOptions,     // 규칙 켜고 끄기 (status_trust_mismatch 기본 꺼짐)
}

impl LintOptions {
    //------------------------------------------------------------------
    // 옵션 JSON 읽기
    // -in : text = '{"all_warnings": true, "errorbook": "/…/errorbook.yaml", "rules": {"status_trust_mismatch": false}}'
    //       ('' 이면 기본값)
    // -out: Ok(LintOptions) | Err('옵션 JSON 오류 …')
    //------------------------------------------------------------------
    pub fn from_json(text: &str) -> Result<LintOptions, String> {
        let mut options = LintOptions::default();
        if text.trim().is_empty() {
            return Ok(options);
        }
        let value: Value = serde_json::from_str(text).map_err(|error| format!("옵션 JSON 오류: {}", error))?;
        let object = match value.as_object() {
            Some(object) => object,
            None => return Err("옵션 JSON 이 객체가 아님".to_string()),
        };
        // 모르는 키는 오타일 수 있으므로 오류로 알림
        for key in object.keys() {
            let is_known = key == "all_warnings" || key == "errorbook" || key == "rules";
            if !is_known {
                return Err(format!("모르는 옵션 키: {}", key));
            }
        }
        options.all_warnings = object.get("all_warnings").and_then(|value| value.as_bool()).unwrap_or(false);
        options.errorbook = value_text(object.get("errorbook"));
        if let Some(Value::Object(rules)) = object.get("rules") {
            options.rules.status_trust_mismatch = rules.get("status_trust_mismatch").and_then(|value| value.as_bool()).unwrap_or(false);
        }
        Ok(options)
    }

    //------------------------------------------------------------------
    // 결과 JSON 에 담을 경고 수 (all_warnings 면 전부)
    //------------------------------------------------------------------
    pub fn max_warnings(&self) -> usize {
        if self.all_warnings {
            return usize::MAX;
        }
        DEFAULT_MAX_WARNINGS
    }
}

//------------------------------------------------------------------
// 번들 점검 (검사 + 오류장부) — CLI · DLL 공통
// -in : root = 번들 루트, profile = 번들 판 형식 프로필, options = LintOptions, now = '2026-12-16T09:10:00+09:00'
// -out: Ok(ValidationReport) — 오류장부를 썼으면 항목마다 status · first_seen · last_seen, report.errorbook
//------------------------------------------------------------------
pub fn lint_bundle(root: &Path, profile: &crate::format::FormatProfile, options: &LintOptions, now: &str) -> Result<ValidationReport, String> {
    // 1) 검사
    let mut report = crate::validate::validate_bundle_with(root, profile, &options.rules)?;
    // 2) 오류장부 (경로가 있을 때만)
    if !options.errorbook.is_empty() {
        update_errorbook(&mut report, Path::new(&options.errorbook), root, &profile.okf_version, now)?;
    }
    Ok(report)
}
