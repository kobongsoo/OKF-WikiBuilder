//----------------------------------------------------------------------
// okfb CLI 시험 — 진짜 실행 파일(okfb)을 불러 번들을 만들고 결과를 본다
// - 실행 : cargo test -p okfb-cli            (자세히 : cargo test -p okfb-cli -- --nocapture)
// - 자료 : tests/samples/src (지어낸 회사 '가나다 주식회사' 의 규정 두 판 · 매뉴얼)
//          tests/samples/parse (그 원본의 가짜 파싱 결과 — sdp 없이 돌리려고, make_parse_cache.py 로 만듦)
// - LLM  : 시험 안에서 띄우는 가짜 OpenAI 호환 서버 (127.0.0.1 임의 포트) — 진짜 모델 · 네트워크 필요 없음
// - 시험 폴더는 시스템 임시 폴더 아래 'okfb-cli-test-…' 에 만들고 끝나면 지움
//----------------------------------------------------------------------

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
const NOW: &str = "2026-01-01T00:00:00+09:00"; // 시각 고정 (log.md · at: 이 실행마다 같게)
static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0); // 시험 폴더 이름 겹치지 않게

//######################################################################################################
// 도우미
//######################################################################################################

//------------------------------------------------------------------
// 저장소 루트 (crates/okfb-cli 의 두 단계 위)
//------------------------------------------------------------------
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().unwrap()
}

//------------------------------------------------------------------
// 시험 자료 폴더 (tests/samples)
//------------------------------------------------------------------
fn samples() -> PathBuf {
    repo_root().join("tests").join("samples")
}

//------------------------------------------------------------------
// 폴더 통째로 복사
//------------------------------------------------------------------
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

//------------------------------------------------------------------
// 시험 하나의 작업 공간 — src(원본 복사본) · bundle(파싱 캐시를 미리 넣은 번들 폴더)
// => Drop 때 지움
//------------------------------------------------------------------
struct Workspace {
    root: PathBuf,
}

impl Workspace {
    fn new(name: &str) -> Workspace {
        let number = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("okfb-cli-test-{}-{}-{}", std::process::id(), number, name));
        let _ = std::fs::remove_dir_all(&root);
        copy_dir(&samples().join("src"), &root.join("src"));
        copy_dir(&samples().join("parse"), &root.join("bundle").join(".okf-cache").join("parse"));
        Workspace { root }
    }

    fn src(&self) -> PathBuf {
        self.root.join("src")
    }

    fn bundle(&self) -> PathBuf {
        self.root.join("bundle")
    }

    fn call_json(&self) -> String {
        json!({"source_root": self.src().display().to_string(), "now": NOW}).to_string()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

//------------------------------------------------------------------
// okfb 실행
// -out: (종료 코드, 표준 출력, 표준 오류)
//------------------------------------------------------------------
fn okfb(args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_okfb"))
        .args(args)
        .env_remove("OKFB_SDP_LIB") // 시험은 파싱 캐시만 씀 (sdp 를 부르면 안 됨)
        .output()
        .expect("okfb 실행 실패");
    let code = output.status.code().unwrap_or(-1);
    (code, String::from_utf8_lossy(&output.stdout).to_string(), String::from_utf8_lossy(&output.stderr).to_string())
}

//------------------------------------------------------------------
// okfb build → 결과 JSON (종료 코드도 같이)
//------------------------------------------------------------------
fn build(workspace: &Workspace, options: &Value) -> (i32, Value) {
    let src = workspace.src().display().to_string();
    let bundle = workspace.bundle().display().to_string();
    let options_text = options.to_string();
    let call_text = workspace.call_json();
    let (code, stdout, stderr) = okfb(&["build", &src, "--out", &bundle, "--options", &options_text, "--call", &call_text]);
    let report: Value = serde_json::from_str(&stdout).unwrap_or_else(|_| panic!("build 출력이 JSON 이 아님\nstdout={}\nstderr={}", stdout, stderr));
    (code, report)
}

//------------------------------------------------------------------
// 규칙 모드 옵션 (LLM 없이)
//------------------------------------------------------------------
fn rule_options() -> Value {
    json!({"plan": {"mode": "rule"}, "summary": {"enabled": false},
           "bundle": {"title": "가나다 시험 번들", "description": "CLI 시험용", "license": "CC0-1.0"}})
}

fn count(report: &Value, key: &str) -> i64 {
    report["counts"][key].as_i64().unwrap_or(-1)
}

fn read(path: PathBuf) -> String {
    std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("파일 없음: {}", path.display()))
}

//######################################################################################################
// 가짜 LLM 서버 (OpenAI 호환 /v1/chat/completions)
// - 구조 계획 요청 : 요약표에서 '제N조' 제목이 있으면 regulation/article, 없으면 manual/heading_level:1
// - 요약 요청     : 첫 조항으로 Term 개념 하나 — 원문에 있는 인용 1개 + 원문에 없는 인용 1개(버려져야 함)
//######################################################################################################
struct FakeLlm {
    url: String,
    hits: Arc<AtomicUsize>, // 받은 요청 수
}

impl FakeLlm {
    fn start() -> FakeLlm {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/chat/completions", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_for_thread = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = match stream {
                    Ok(stream) => stream,
                    Err(_) => continue,
                };
                hits_for_thread.fetch_add(1, Ordering::SeqCst);
                let request = read_http_body(&mut stream);
                let content = answer_for(&request);
                let body = json!({"choices": [{"message": {"role": "assistant", "content": content}}]}).to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        FakeLlm { url, hits }
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

//------------------------------------------------------------------
// HTTP 요청에서 본문 JSON 만 읽기 (Content-Length 만큼)
//------------------------------------------------------------------
fn read_http_body(stream: &mut std::net::TcpStream) -> Value {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break; // 머리 끝
        }
        let lower = trimmed.to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("content-length:") {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body).unwrap();
    serde_json::from_slice(&body).unwrap_or(Value::Null)
}

//------------------------------------------------------------------
// 요청 → 답 글 (구조 계획 또는 요약)
//------------------------------------------------------------------
fn answer_for(request: &Value) -> String {
    let messages = request["messages"].as_array().cloned().unwrap_or_default();
    let system = messages.first().and_then(|message| message["content"].as_str()).unwrap_or("").to_string();
    let user = messages.get(1).and_then(|message| message["content"].as_str()).unwrap_or("").to_string();
    if system.contains("분류자") {
        return plan_answer(&user);
    }
    summary_answer(&user)
}

//------------------------------------------------------------------
// 구조 계획 답
//------------------------------------------------------------------
fn plan_answer(user: &str) -> String {
    // 요약표 JSON = '[문서 요약표]\n' 뒤 ~ '\n\n위 문서' 앞
    let start = user.find("[문서 요약표]\n").map(|index| index + "[문서 요약표]\n".len()).unwrap_or(0);
    let end = user.find("\n\n위 문서").unwrap_or(user.len());
    let card: Value = serde_json::from_str(&user[start..end]).unwrap_or(Value::Null);
    let headings = card["headings"].as_array().cloned().unwrap_or_default();

    // 제목 [수준, 'L0003', 글] 에서 꼴 찾기
    let find = |predicate: &dyn Fn(i64, &str) -> bool| -> Option<String> {
        for heading in &headings {
            let level = heading[0].as_i64().unwrap_or(0);
            let id = heading[1].as_str().unwrap_or("");
            let text = heading[2].as_str().unwrap_or("");
            if predicate(level, text) {
                return Some(id.to_string());
            }
        }
        None
    };
    let article = find(&|_, text| text.starts_with('제') && text.contains("조("));
    let chapter = find(&|_, text| text.starts_with('제') && text.contains("장 "));
    let answer = match article {
        Some(article_id) => json!({
            "kind": "regulation", "title": "", "effective_date": "", "domain": "복리후생",
            "unit": {"marker": "article", "examples": [article_id]},
            "chapters": match chapter { Some(id) => json!([{"marker": "chapter", "examples": [id]}]), None => json!([]) },
            "summary": true, "reason": "제N조 조문이 있음",
        }),
        None => {
            let first_level_one = find(&|level, _| level == 1).unwrap_or_default();
            json!({
                "kind": "manual", "title": "", "effective_date": "", "domain": "업무 시스템",
                "unit": {"marker": "heading_level:1", "examples": [first_level_one]},
                "chapters": [], "summary": false, "reason": "번호 붙은 큰 제목으로 나뉨",
            })
        }
    };
    answer.to_string()
}

//------------------------------------------------------------------
// 요약 답 — '=== A1 | 제1조(목적) ===' 다음 줄이 조항 글
//------------------------------------------------------------------
fn summary_answer(user: &str) -> String {
    let lines: Vec<&str> = user.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        if !(line.starts_with("=== ") && line.ends_with(" ===")) {
            continue;
        }
        let inner = line.trim_start_matches("=== ").trim_end_matches(" ===");
        let mut parts = inner.splitn(2, " | ");
        let article_id = parts.next().unwrap_or("").to_string();
        let label = parts.next().unwrap_or("").to_string();
        let text = lines.get(index + 1).copied().unwrap_or("");
        let quote: String = text.chars().take(15).collect(); // 원문 앞 15글자 = 원문에 그대로 있음
        if quote.chars().count() < 10 {
            continue;
        }
        return json!({"concepts": [{
            "type": "Term", "title": format!("{} 용어", label), "description": "시험용 개념", "tags": ["시험"],
            "claims": [
                {"section": "정의", "text": quote, "quote": quote, "article": article_id},
                {"section": "정의", "text": "원문에 없는 말", "quote": "이 문장은 원문 어디에도 없습니다", "article": article_id},
            ],
        }]})
        .to_string();
    }
    json!({"concepts": []}).to_string()
}

//------------------------------------------------------------------
// LLM 모드 옵션 (가짜 서버 + 주제 목록)
//------------------------------------------------------------------
fn llm_options(server: &FakeLlm) -> Value {
    json!({
        "plan": {"mode": "llm"},
        "llm": {"url": server.url, "model": "fake-model", "label": "fake", "json_schema": false, "retry": 0},
        "bundle": {"title": "가나다 시험 번들", "description": "CLI 시험용", "license": "CC0-1.0",
                   "domains": [{"name": "복리후생", "hint": "경조금 · 학자금"}, {"name": "업무 시스템", "hint": "메신저 · 사내 시스템"}]},
    })
}

//######################################################################################################
// 시험
//######################################################################################################

//------------------------------------------------------------------
// 1) version · formats · 모르는 명령
//------------------------------------------------------------------
#[test]
fn version_and_formats() {
    let (code, stdout, _) = okfb(&["version"]);
    assert_eq!(code, 0);
    assert!(stdout.starts_with("okf-builder "), "version 출력: {}", stdout);

    let (code, stdout, _) = okfb(&["formats"]);
    assert_eq!(code, 0);
    let formats: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(formats["current"], "0.3");

    let (code, _, stderr) = okfb(&["없는명령"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("모르는 명령"));
}

//------------------------------------------------------------------
// 2) 규칙 모드 빌드 — 문서 · 절 · 판 잇기 · 검사 · 잠금 파일 없음
//------------------------------------------------------------------
#[test]
fn build_rule_mode() {
    let workspace = Workspace::new("rule");
    let (code, report) = build(&workspace, &rule_options());
    assert_eq!(code, 0, "{}", report);
    assert_eq!(report["conformant"], true);
    assert_eq!(count(&report, "documents"), 3);
    assert_eq!(count(&report, "failed"), 0);
    assert_eq!(count(&report, "deprecated_versions"), 1); // 2024 판 → 2025 판
    assert_eq!(count(&report, "plan_llm_calls"), 0);

    let bundle = workspace.bundle();
    // 문서 개념 · 조항 개념 · 원본 개념
    let old_doc = read(bundle.join("regulations/복리후생규정@2024-01-01.md"));
    assert!(old_doc.contains("status: deprecated"), "옛 판은 deprecated:\n{}", old_doc);
    assert!(old_doc.contains("superseded_by: /regulations/복리후생규정@2025-03-01.md"));
    let article = read(bundle.join("regulations/복리후생규정@2025-03-01/경조금.md"));
    assert!(article.contains("700,000원"), "조항 본문은 원문 그대로:\n{}", article);
    assert!(article.contains("type: Article"));
    assert!(bundle.join("sources/복리후생규정_25.03.01.md").is_file());
    assert!(bundle.join("manuals/사내-메신저-사용-매뉴얼/설치.md").is_file());
    // 예약 파일
    assert!(read(bundle.join("index.md")).contains("okf_version: '0.3'"));
    assert!(read(bundle.join("log.md")).contains("## 2026-01-01"));
    assert!(bundle.join("AGENTS.md").is_file());
    // 규칙 모드는 잠금 파일을 쓰지 않음
    assert!(!bundle.join("okf.lock.json").exists());
}

//------------------------------------------------------------------
// 3) 다시 빌드하면 바뀌는 파일 0 (증분 · 재현성)
//------------------------------------------------------------------
#[test]
fn rebuild_changes_nothing() {
    let workspace = Workspace::new("rebuild");
    let (_, first) = build(&workspace, &rule_options());
    let (code, second) = build(&workspace, &rule_options());
    assert_eq!(code, 0);
    assert_eq!(count(&second, "changed"), 0, "{}", second["counts"]);
    assert_eq!(count(&second, "unchanged"), count(&first, "added"));
}

//------------------------------------------------------------------
// 4) 원본이 사라지면 그 개념도 지움
//------------------------------------------------------------------
#[test]
fn removed_source_is_deleted() {
    let workspace = Workspace::new("remove");
    build(&workspace, &rule_options());
    std::fs::remove_dir_all(workspace.src().join("매뉴얼")).unwrap();
    let (code, report) = build(&workspace, &rule_options());
    assert_eq!(code, 0);
    assert!(count(&report, "removed") >= 5, "{}", report["counts"]);
    assert!(!workspace.bundle().join("manuals/사내-메신저-사용-매뉴얼.md").exists());
    assert_eq!(report["conformant"], true);
}

//------------------------------------------------------------------
// 5) validate — 적합이면 0, 망가뜨리면 3
//------------------------------------------------------------------
#[test]
fn validate_detects_broken_bundle() {
    let workspace = Workspace::new("validate");
    build(&workspace, &rule_options());
    let bundle = workspace.bundle().display().to_string();

    let (code, stdout, _) = okfb(&["validate", &bundle]);
    assert_eq!(code, 0, "{}", stdout);
    assert!(stdout.contains("적합"));

    // 개념 하나의 앞머리 YAML 을 깨뜨림 (닫히지 않은 목록)
    // => type 만 지우면 OKF 규칙상 '개념 아님' 경고일 뿐 오류가 아니다
    let broken = workspace.bundle().join("regulations/복리후생규정@2025-03-01/목적.md");
    let text = read(broken.clone()).replacen("type: Article\n", "type: Article\ntags: [닫히지 않은 목록\n", 1);
    std::fs::write(&broken, text).unwrap();
    let (code, stdout, _) = okfb(&["validate", &bundle, "--json"]);
    assert_eq!(code, 3, "{}", stdout);
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["conformant"], false);
}

//------------------------------------------------------------------
// [bong][2026-12-16] 5-1) validate 확장 (AR-002) — 결함 시험 번들 · --all 이 번들 경로를 먹지 않음 · --errorbook
//------------------------------------------------------------------
#[test]
fn validate_lint_defects_and_errorbook() {
    // 1) 결함 번들 → 5종 코드 (적합이므로 종료 0), 스위치를 번들 경로 앞에 둬도 됨
    let bundle = samples().join("lint_defects").display().to_string();
    let (code, stdout, stderr) = okfb(&["validate", "--all", "--json", &bundle]);
    assert_eq!(code, 0, "{}{}", stdout, stderr);
    let report: Value = serde_json::from_str(&stdout).unwrap();
    let counts = &report["warning_counts"];
    assert_eq!(counts["broken_link"], 1);
    assert_eq!(counts["duplicate_title"], 2);
    assert_eq!(counts["empty_body"], 1);
    assert_eq!(counts["no_sources"], 1);
    assert_eq!(counts["orphan_concept"], 1);
    assert_eq!(report["warning_count"], 6);
    assert!(counts.get("status_trust_mismatch").is_none()); // 기본 꺼짐

    // 2) --status-trust 로 켬
    let (_, stdout, _) = okfb(&["validate", &bundle, "--json", "--status-trust"]);
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["warning_counts"]["status_trust_mismatch"], 1);

    // 3) --errorbook — 장부를 쓰고, 두 번째 회차는 모두 open
    let workspace = Workspace::new("lint_errorbook");
    let book = workspace.root.join("book/errorbook.yaml").display().to_string();
    let (code, stdout, _) = okfb(&["validate", &bundle, "--json", "--errorbook", &book]);
    assert_eq!(code, 0);
    let first: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(first["errorbook"]["summary"]["new"], 6);
    let (_, stdout, _) = okfb(&["validate", &bundle, "--errorbook", &book]);
    assert!(stdout.contains("new 0, open 6, closed 0"), "{}", stdout);

    // 4) 깨끗한 번들 → 경고 0
    let clean = samples().join("lint_clean").display().to_string();
    let (code, stdout, _) = okfb(&["validate", &clean, "--json", "--status-trust"]);
    assert_eq!(code, 0);
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["warning_count"], 0);
}

//------------------------------------------------------------------
// 6) LLM 모드 — 계획 · 주제 · 요약 개념(인용 검사) · 잠금 파일 · 두 번째 빌드는 LLM 0번
//------------------------------------------------------------------
#[test]
fn build_llm_mode_with_lock() {
    let server = FakeLlm::start();
    let workspace = Workspace::new("llm");
    let (code, report) = build(&workspace, &llm_options(&server));
    assert_eq!(code, 0, "{}", report);
    assert_eq!(report["conformant"], true);
    assert_eq!(count(&report, "plan_llm_calls"), 3);
    for document in report["documents"].as_array().unwrap() {
        assert_eq!(document["plan_source"], "llm", "{}", document);
    }
    // 요약 : 원문에 있는 인용은 남고, 없는 인용은 버려짐
    assert!(count(&report, "summary_concepts") >= 1, "{}", report["summary"]);
    assert!(report["summary"]["claims_kept"].as_i64().unwrap() >= 1);
    assert!(report["summary"]["drop_reasons"]["quote_not_found"].as_i64().unwrap() >= 1);
    // 잠금 파일 · 주제
    let lock: Value = serde_json::from_str(&read(workspace.bundle().join("okf.lock.json"))).unwrap();
    let entry = &lock["documents"]["규정/복리후생규정_25.03.01.txt"];
    assert_eq!(entry["kind"], "regulation");
    assert_eq!(entry["unit"], "article");
    assert_eq!(entry["domain"], "복리후생");
    let index = read(workspace.bundle().join("index.md"));
    assert!(index.contains("# 주제") && index.contains("## 업무 시스템"), "{}", index);

    // 두 번째 빌드 : 계획은 잠금, 요약은 캐시 → 서버를 부르지 않음
    let hits_before = server.hits();
    let (code, second) = build(&workspace, &llm_options(&server));
    assert_eq!(code, 0);
    assert_eq!(count(&second, "plan_llm_calls"), 0);
    assert_eq!(count(&second, "changed"), 0, "{}", second["counts"]);
    assert_eq!(server.hits(), hits_before, "두 번째 빌드에서 LLM 을 불렀음");
    assert_eq!(second["documents"][0]["plan_source"], "lock");
}

//------------------------------------------------------------------
// 7) LLM 서버가 없으면 규칙으로 물러섬 (llm.required=false 기본)
//------------------------------------------------------------------
#[test]
fn llm_unreachable_falls_back_to_rule() {
    let workspace = Workspace::new("nollm");
    let options = json!({"plan": {"mode": "llm"}, "summary": {"enabled": false},
                         "llm": {"url": "http://127.0.0.1:9/v1/chat/completions", "retry": 0, "timeout_sec": 2}});
    let (code, report) = build(&workspace, &options);
    assert_eq!(code, 0, "{}", report);
    assert_eq!(count(&report, "documents"), 3);
    for document in report["documents"].as_array().unwrap() {
        assert_eq!(document["plan_source"], "rule", "{}", document);
    }
}

//------------------------------------------------------------------
// 8) plan 명령 — 잠금 파일만 쓰고 개념 파일은 쓰지 않음
//------------------------------------------------------------------
#[test]
fn plan_writes_only_lock() {
    let server = FakeLlm::start();
    let workspace = Workspace::new("plan");
    let src = workspace.src().display().to_string();
    let bundle = workspace.bundle().display().to_string();
    let options_text = llm_options(&server).to_string();
    let call_text = workspace.call_json();
    let (code, stdout, stderr) = okfb(&["plan", &src, "--out", &bundle, "--options", &options_text, "--call", &call_text]);
    assert_eq!(code, 0, "{}", stderr);
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["documents"].as_array().unwrap().len(), 3);
    assert!(workspace.bundle().join("okf.lock.json").is_file());
    assert!(!workspace.bundle().join("index.md").exists());
    assert!(!workspace.bundle().join("regulations").exists());
}

//------------------------------------------------------------------
// 9) migrate — 키 이름만 바꾼 가짜 0.4 판으로 옮기고 그 판으로 검사, 다시 0.3 으로
//------------------------------------------------------------------
#[test]
fn migrate_to_custom_profile_and_back() {
    let workspace = Workspace::new("migrate");
    build(&workspace, &rule_options());
    let bundle = workspace.bundle().display().to_string();

    // 가짜 0.4 프로필 : description → summary, tags → keywords
    let profile_text = read(repo_root().join("formats/okf-0.3.yaml"))
        .replace("okf_version: \"0.3\"", "okf_version: \"0.4\"")
        .replace("    description: \"description\"", "    description: \"summary\"")
        .replace("    tags: \"tags\"", "    tags: \"keywords\"");
    let profile_path = workspace.root.join("fake-0.4.yaml");
    std::fs::write(&profile_path, profile_text).unwrap();
    let options_04 = json!({"format": {"okf_version": "0.4", "profile": profile_path.display().to_string()}}).to_string();

    let (code, stdout, stderr) = okfb(&["migrate", &bundle, "--to", "0.4", "--options", &options_04, "--call", &workspace.call_json()]);
    assert_eq!(code, 0, "{}", stderr);
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["from"], "0.3");
    let article = read(workspace.bundle().join("regulations/복리후생규정@2025-03-01/경조금.md"));
    assert!(article.contains("\nsummary: ") && !article.contains("\ndescription: "), "{}", article);

    // 0.4 프로필로는 적합, 0.3 만 아는 기본 옵션으로는 판을 모름
    let (code, _, _) = okfb(&["validate", &bundle, "--options", &options_04]);
    assert_eq!(code, 0);
    let (code, _, stderr) = okfb(&["validate", &bundle]);
    assert_eq!(code, 1, "{}", stderr);

    // 0.3 으로 되돌리면 처음과 같은 키
    let (code, _, stderr) = okfb(&["migrate", &bundle, "--to", "0.3", "--options", &options_04, "--call", &workspace.call_json()]);
    assert_eq!(code, 0, "{}", stderr);
    let article = read(workspace.bundle().join("regulations/복리후생규정@2025-03-01/경조금.md"));
    assert!(article.contains("\ndescription: "));
    let (code, _, _) = okfb(&["validate", &bundle]);
    assert_eq!(code, 0);
}

//------------------------------------------------------------------
// 10) profile — 파싱 결과에서 LLM 에 줄 요약표
//------------------------------------------------------------------
#[test]
fn profile_shows_card() {
    let parse_dir = samples().join("parse");
    let mut card_found = false;
    for entry in std::fs::read_dir(&parse_dir).unwrap() {
        let path = entry.unwrap().path();
        let (code, stdout, stderr) = okfb(&["profile", &path.display().to_string(), "--name", "복리후생규정_25.03.01.txt"]);
        assert_eq!(code, 0, "{}", stderr);
        let card: Value = serde_json::from_str(&stdout).unwrap();
        assert!(card["blocks"].as_i64().unwrap() > 0);
        if card["patterns"]["article"]["count"].as_i64().unwrap_or(0) >= 6 {
            card_found = true; // 규정 파일 : 제N조 6개
        }
    }
    assert!(card_found, "규정 요약표에서 article 꼴 6개를 못 찾음");
}

//------------------------------------------------------------------
// 11) 잘못된 옵션 · 없는 폴더는 종료 코드 1
//------------------------------------------------------------------
#[test]
fn bad_inputs_fail() {
    let workspace = Workspace::new("bad");
    let src = workspace.src().display().to_string();
    let bundle = workspace.bundle().display().to_string();

    let (code, _, stderr) = okfb(&["build", &src, "--out", &bundle, "--options", r#"{"plan": {"mode": "아무거나"}}"#]);
    assert_eq!(code, 1);
    assert!(stderr.contains("plan.mode"), "{}", stderr);

    // 모르는 키 (오타) — 조용히 무시하지 않고 오류
    let (code, _, stderr) = okfb(&["build", &src, "--out", &bundle, "--options", r#"{"plan": {"mode": "rule"}, "sumary": {"enabled": false}}"#]);
    assert_eq!(code, 1);
    assert!(stderr.contains("모르는 키 'sumary'") && stderr.contains("summary"), "{}", stderr);
    let (code, _, stderr) = okfb(&["build", &src, "--out", &bundle, "--options", r#"{"plan": {"mode": "rule"}}"#, "--call", r#"{"replan": [], "dryrun": true}"#]);
    assert_eq!(code, 1);
    assert!(stderr.contains("모르는 키 'dryrun'"), "{}", stderr);

    let (code, _, stderr) = okfb(&["build", "/없는/폴더", "--out", &bundle, "--options", r#"{"plan": {"mode": "rule"}}"#]);
    assert_eq!(code, 1);
    assert!(stderr.contains("원본 폴더 없음"), "{}", stderr);

    let (code, _, _) = okfb(&["validate", "/없는/번들"]);
    assert_ne!(code, 0);
}
