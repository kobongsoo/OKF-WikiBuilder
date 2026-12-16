//----------------------------------------------------------------------
// 번들 점검(validate 확장) · 오류장부 시험 (AgenticRAG AR-002 — 작업 목록 W02 · W09)
// - 실행 : cargo test -p okfb-core --test lint
// - 시험 번들 : tests/samples/lint_defects (결함 5종) · tests/samples/lint_clean (결함 없음)
//----------------------------------------------------------------------

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use okfb_core::errorbook::{lint_bundle, LintOptions};
use okfb_core::format::FormatProfile;
use okfb_core::validate::{edit_distance, make_issue_id, suggest_target, validate_bundle_with, ConceptKey, ValidateOptions, ValidationReport};

//------------------------------------------------------------------
// 저장소 루트 · 시험 번들 경로
//------------------------------------------------------------------
fn sample(name: &str) -> PathBuf {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")); // crates/okfb-core
    crate_dir.join("../../tests/samples").join(name)
}

fn profile() -> FormatProfile {
    FormatProfile::load(Some("0.3"), None).unwrap()
}

//------------------------------------------------------------------
// 폴더 통째로 복사 (오류장부 시험은 번들을 고쳐 가며 돌리므로 임시 폴더에서)
//------------------------------------------------------------------
fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

//------------------------------------------------------------------
// 임시 작업 폴더 (이름 + 프로세스 id 로 겹치지 않게, 끝나면 지움)
//------------------------------------------------------------------
struct TempBundle {
    dir: PathBuf,
}

impl TempBundle {
    fn new(name: &str) -> TempBundle {
        let dir = std::env::temp_dir().join(format!("okfb-lint-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        copy_dir(&sample("lint_defects"), &dir.join("bundle"));
        TempBundle { dir }
    }
    fn bundle(&self) -> PathBuf {
        self.dir.join("bundle")
    }
    fn errorbook(&self) -> PathBuf {
        self.bundle().join(".okf-lint/errorbook.yaml")
    }
}

impl Drop for TempBundle {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

//------------------------------------------------------------------
// 코드별 경고 수
//------------------------------------------------------------------
fn codes(report: &ValidationReport) -> BTreeMap<String, usize> {
    report.warning_counts()
}

fn expected_defect_codes() -> BTreeMap<String, usize> {
    let mut expected: BTreeMap<String, usize> = BTreeMap::new();
    expected.insert("broken_link".into(), 1);
    expected.insert("duplicate_title".into(), 2); // 1쌍 → 개념마다 하나씩
    expected.insert("empty_body".into(), 1);
    expected.insert("no_sources".into(), 1);
    expected.insert("orphan_concept".into(), 1);
    expected
}

//######################################################################################################
// 규칙 (W02)
//######################################################################################################

#[test]
fn defects_detected_exactly() {
    // 결함 5종이 정확히 그 코드로, 다른 경고 없이 나온다 (status_trust_mismatch 는 기본 꺼짐)
    let report = validate_bundle_with(&sample("lint_defects"), &profile(), &ValidateOptions::default()).unwrap();
    assert!(report.is_conformant());
    assert_eq!(codes(&report), expected_defect_codes());
}

#[test]
fn clean_bundle_has_no_warnings() {
    // 깨끗한 번들은 새 규칙을 켜도 경고 0
    let options = ValidateOptions { status_trust_mismatch: true };
    let report = validate_bundle_with(&sample("lint_clean"), &profile(), &options).unwrap();
    assert!(report.errors.is_empty());
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn status_trust_mismatch_only_when_enabled() {
    let options = ValidateOptions { status_trust_mismatch: true };
    let report = validate_bundle_with(&sample("lint_defects"), &profile(), &options).unwrap();
    let counts = codes(&report);
    assert_eq!(counts.get("status_trust_mismatch"), Some(&1));
    let mismatch = report.warnings.iter().find(|issue| issue.code == "status_trust_mismatch").unwrap();
    assert_eq!(mismatch.path, "notes/출처-없음.md");
}

#[test]
fn toc_only_concept_is_not_orphan() {
    // '출장비-규정.md' 는 notes/index.md 목록에만 있다 → 고아 아님. 고아는 '고아.md' 하나
    let report = validate_bundle_with(&sample("lint_defects"), &profile(), &ValidateOptions::default()).unwrap();
    let orphans: Vec<&str> = report.warnings.iter().filter(|issue| issue.code == "orphan_concept").map(|issue| issue.path.as_str()).collect();
    assert_eq!(orphans, vec!["notes/고아.md"]);
}

#[test]
fn broken_link_has_target_and_suggestion() {
    let report = validate_bundle_with(&sample("lint_defects"), &profile(), &ValidateOptions::default()).unwrap();
    let broken = report.warnings.iter().find(|issue| issue.code == "broken_link").unwrap();
    assert_eq!(broken.path, "notes/끊긴-링크.md");
    assert_eq!(broken.target, "/notes/출장비규정.md");
    assert_eq!(broken.suggestion, "/notes/출장비-규정.md");
}

#[test]
fn suggestion_only_for_unique_candidate() {
    let keys = vec![
        ConceptKey { rel_path: "a/출장비-규정.md".into(), keys: vec!["출장비규정".into()] },
        ConceptKey { rel_path: "b/출장비-규정.md".into(), keys: vec!["출장비규정".into()] },
        ConceptKey { rel_path: "c/경조사지원규정@2012-01-01.md".into(), keys: vec!["경조사지원규정@20120101".into(), "경조사지원규정".into()] },
    ];
    // 같은 이름이 둘 → 제안 안 함
    assert_eq!(suggest_target("x/출장비규정.md", &keys), "");
    // '@판' 을 뗀 이름이 하나 → 제안
    assert_eq!(suggest_target("x/경조사-지원규정.md", &keys), "/c/경조사지원규정@2012-01-01.md");
    // 편집 거리 1 (지원 → 지급) 인 후보 하나 → 제안
    assert_eq!(suggest_target("x/경조사지급규정.md", &keys), "/c/경조사지원규정@2012-01-01.md");
    // 아무것도 비슷하지 않음
    assert_eq!(suggest_target("x/전혀다른문서이름.md", &keys), "");
}

#[test]
fn edit_distance_basics() {
    assert_eq!(edit_distance("출장비규정", "출장비규정", 2), 0);
    assert_eq!(edit_distance("출장비규정", "출장비규칙", 2), 1);
    assert_eq!(edit_distance("abc", "abcdef", 2), 3); // 길이 차이 3 > 2 → limit+1
}

#[test]
fn issue_ids_are_stable() {
    // 1) 같은 입력이면 같은 id, 길이 12
    let first = make_issue_id("broken_link", "notes/a.md", "/notes/b.md");
    assert_eq!(first, make_issue_id("broken_link", "notes/a.md", "/notes/b.md"));
    assert_eq!(first.len(), 12);
    // 2) 대상이 다르면 다른 id
    assert_ne!(first, make_issue_id("broken_link", "notes/a.md", "/notes/c.md"));
    // 3) 두 번 검사해도 id 가 같고, 번들 안에서 id 가 겹치지 않음
    let report_one = validate_bundle_with(&sample("lint_defects"), &profile(), &ValidateOptions::default()).unwrap();
    let report_two = validate_bundle_with(&sample("lint_defects"), &profile(), &ValidateOptions::default()).unwrap();
    let ids_one: Vec<String> = report_one.warnings.iter().map(|issue| issue.issue_id.clone()).collect();
    let ids_two: Vec<String> = report_two.warnings.iter().map(|issue| issue.issue_id.clone()).collect();
    assert_eq!(ids_one, ids_two);
    let mut unique = ids_one.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), ids_one.len());
    // 4) id 는 메시지와 무관 (code · 경로 · 대상만)
    let broken = report_one.warnings.iter().find(|issue| issue.code == "broken_link").unwrap();
    assert_eq!(broken.issue_id, make_issue_id("broken_link", &broken.path, &broken.target));
}

#[test]
fn json_has_new_fields_and_all_warnings() {
    let report = validate_bundle_with(&sample("lint_defects"), &profile(), &ValidateOptions::default()).unwrap();
    // 1) 기본(200) — 잘리지 않음, 항목에 issue_id · severity
    let json = report.to_json(200);
    assert_eq!(json["warning_count"], 6);
    assert_eq!(json["warnings_truncated"], false);
    assert_eq!(json["warnings"][0]["severity"], "warning");
    assert_eq!(json["warnings"][0]["issue_id"].as_str().unwrap().len(), 12);
    // 2) 한도 2 → 잘렸다고 표시
    let limited = report.to_json(2);
    assert_eq!(limited["warnings"].as_array().unwrap().len(), 2);
    assert_eq!(limited["warnings_truncated"], true);
}

//######################################################################################################
// 오류장부 (W09)
//######################################################################################################

#[test]
fn errorbook_compares_runs() {
    let workspace = TempBundle::new("compare");
    let options = LintOptions { errorbook: workspace.errorbook().display().to_string(), ..Default::default() };

    // 1) 첫 회차 — 모두 new
    let first = lint_bundle(&workspace.bundle(), &profile(), &options, "2026-12-16T09:00:00+09:00").unwrap();
    let summary = &first.errorbook.as_ref().unwrap()["summary"];
    assert_eq!(summary["new"], 6);
    assert_eq!(summary["open"], 0);
    assert_eq!(summary["closed"], 0);
    assert!(workspace.errorbook().exists());

    // 2) 둘째 회차 — 빈 본문 · 출처 없음 고침(closed 2), 새 고아 하나(new 1), 나머지 남음(open 4)
    let empty_path = workspace.bundle().join("notes/빈-본문.md");
    let empty_text = fs::read_to_string(&empty_path).unwrap();
    fs::write(&empty_path, format!("{}내용을 채움.\n", empty_text)).unwrap();
    let no_source_path = workspace.bundle().join("notes/출처-없음.md");
    let no_source_text = fs::read_to_string(&no_source_path).unwrap();
    let fixed_text = no_source_text.replace("status: stable", "sources:\n- id: s1\n  resource: /sources/원본.md\nstatus: stable");
    fs::write(&no_source_path, fixed_text).unwrap();
    let orphan_text = fs::read_to_string(workspace.bundle().join("notes/고아.md")).unwrap();
    fs::write(workspace.bundle().join("notes/새-고아.md"), orphan_text.replace("고아 개념", "새 고아 개념")).unwrap();

    let second = lint_bundle(&workspace.bundle(), &profile(), &options, "2026-12-17T09:00:00+09:00").unwrap();
    let summary = &second.errorbook.as_ref().unwrap()["summary"];
    assert_eq!(summary["new"], 1);
    assert_eq!(summary["open"], 4);
    assert_eq!(summary["closed"], 2);
    // 남은 항목은 first_seen 유지, 새 항목은 오늘
    let broken = second.warnings.iter().find(|issue| issue.code == "broken_link").unwrap();
    assert_eq!(broken.status, "open");
    assert_eq!(broken.first_seen, "2026-12-16");
    assert_eq!(broken.last_seen, "2026-12-17");
    let new_orphan = second.warnings.iter().find(|issue| issue.path == "notes/새-고아.md").unwrap();
    assert_eq!(new_orphan.status, "new");
    assert_eq!(new_orphan.first_seen, "2026-12-17");
    // 장부 파일에 closed 가 한 번 남음
    let book_text = fs::read_to_string(workspace.errorbook()).unwrap();
    assert!(book_text.contains("status: closed"));

    // 3) 셋째 회차 (그대로) — closed 는 지워지고 new 였던 것도 open
    let third = lint_bundle(&workspace.bundle(), &profile(), &options, "2026-12-18T09:00:00+09:00").unwrap();
    let summary = &third.errorbook.as_ref().unwrap()["summary"];
    assert_eq!(summary["new"], 0);
    assert_eq!(summary["open"], 5);
    assert_eq!(summary["closed"], 0);
    let book_text = fs::read_to_string(workspace.errorbook()).unwrap();
    assert!(!book_text.contains("status: closed"));
}

#[test]
fn broken_errorbook_starts_over() {
    let workspace = TempBundle::new("broken_book");
    fs::create_dir_all(workspace.errorbook().parent().unwrap()).unwrap();
    fs::write(workspace.errorbook(), "issues: [이건: 깨진\n  - yaml").unwrap();
    let options = LintOptions { errorbook: workspace.errorbook().display().to_string(), ..Default::default() };
    let report = lint_bundle(&workspace.bundle(), &profile(), &options, "2026-12-16T09:00:00+09:00").unwrap();
    let errorbook = report.errorbook.as_ref().unwrap();
    assert_eq!(errorbook["summary"]["new"], 6);
    assert!(!errorbook["warning"].as_str().unwrap().is_empty());
}

#[test]
fn lint_never_touches_bundle_files() {
    // 점검 전후 번들 .md 파일 내용이 같다 (오류장부만 '.okf-lint/' 에 생김)
    let workspace = TempBundle::new("readonly");
    let before = fs::read_to_string(workspace.bundle().join("notes/끊긴-링크.md")).unwrap();
    let options = LintOptions { errorbook: workspace.errorbook().display().to_string(), all_warnings: true, ..Default::default() };
    lint_bundle(&workspace.bundle(), &profile(), &options, "2026-12-16T09:00:00+09:00").unwrap();
    let after = fs::read_to_string(workspace.bundle().join("notes/끊긴-링크.md")).unwrap();
    assert_eq!(before, after);
    // 장부를 쓴 뒤 다시 검사해도 '.okf-lint' 는 번들에 속하지 않아 결과가 같다
    let again = validate_bundle_with(&workspace.bundle(), &profile(), &ValidateOptions::default()).unwrap();
    assert_eq!(codes(&again), expected_defect_codes());
}

#[test]
fn lint_options_from_json() {
    let options = LintOptions::from_json(r#"{"all_warnings": true, "errorbook": "/tmp/x.yaml", "rules": {"status_trust_mismatch": true}}"#).unwrap();
    assert!(options.all_warnings);
    assert_eq!(options.errorbook, "/tmp/x.yaml");
    assert!(options.rules.status_trust_mismatch);
    assert_eq!(options.max_warnings(), usize::MAX);
    assert!(LintOptions::from_json("").is_ok());
    assert!(LintOptions::from_json(r#"{"all_warning": true}"#).is_err()); // 오타 키
}
