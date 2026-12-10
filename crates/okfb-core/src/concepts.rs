//----------------------------------------------------------------------
// ⑦ 요약 개념 (설계서 4.8) — LLM 이 문서의 단위들을 읽고 요약 개념(Benefit · Term · Procedure · Role …)을 뽑는다
// - okf_gen.concepts 를 옮김. 뽑을 type · 뜻 · 절 · 폴더는 종류 표(kinds)의 summary_types 에서 온다
// - 주장(claim)마다 인용 검사를 통과해야 남는다. 주장이 하나도 안 남으면 개념도 버린다
// - 여러 문서에서 같은 개념(같은 type · 같은 파일 이름)이 나오면 한 파일로 합치고 문서별 절로 나눈다
// - LLM 결과는 '<캐시>/llm/' 에 저장 → 단위 글 · 프롬프트 판 · 모델이 같으면 다시 부르지 않음
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let output = generate_summary_concepts(&documents, &drafts, &settings, &mut backend, &cache_dir, false, &mut progress)?;
//--------------------------------------------------------------------------------

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::time::Instant;

use crate::build::{ProgressFn, SummaryOutput};
use crate::kinds::KindTable;
use crate::llm::LlmBackend;
use crate::model::{read_text, value_text, write_text};
use crate::options::{HostOptions, SummaryOptions};
use crate::pyjson;
use crate::quote_check::check_claim;
use crate::structure::{ConceptDraft, DocumentStructure};
use crate::text::{char_len, make_slug, py_strip, sha256_hex};

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
pub const PROMPT_VERSION: &str = "c1"; // 박힌 프롬프트의 판 — 바꾸면 올린다 (LLM 캐시가 새로 만들어짐)
const BUILTIN_PROMPT: &str = include_str!("../../../prompts/summary.ko.txt");
const MAX_CONCEPTS_PER_CALL: usize = 15; // 한 번 호출에서 받아들이는 개념 수 상한 (넘으면 앞에서부터)
const MAX_TAGS: usize = 8; // 합친 개념의 태그 수 상한
const MAX_KNOWN_TITLES: usize = 200; // 프롬프트에 넣는 '이미 있는 개념' 수 상한
const BATCH_OVERHEAD_CHARS: usize = 20; // 단위 하나당 머리 줄 몫
const OTHER_SECTION: &str = "기타"; // 모르는 절 이름이 가는 곳
static FENCE_START: Lazy<Regex> = Lazy::new(|| Regex::new(r"^```(?:json)?\s*").unwrap());
static FENCE_END: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s*```$").unwrap());
static JSON_LINE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"^(\s*"[A-Za-z_]+"\s*:\s*")(.*)("\s*,?\s*)$"#).unwrap());

//------------------------------------------------------------------
// 요약 단계 설정 묶음
//------------------------------------------------------------------
pub struct SummarySettings<'a> {
    pub kinds: &'a KindTable,       // 요약 type · 폴더 · 절
    pub host: &'a HostOptions,      // 확장 키 앞머리
    pub summary: &'a SummaryOptions, // 문서당 개념 수 · 입력 글자 수
    pub prompt_text: String,        // 시스템 프롬프트 틀 (비면 박힌 것)
    pub prompt_version: String,     // 캐시 키에 넣는 프롬프트 판
}

//------------------------------------------------------------------
// 시스템 프롬프트 만들기 (틀의 {types} · {sections} · {max_concepts} 채우기)
//------------------------------------------------------------------
pub fn build_system_prompt(settings: &SummarySettings, type_names: &[String]) -> String {
    let template = if settings.prompt_text.is_empty() { BUILTIN_PROMPT.to_string() } else { settings.prompt_text.clone() };
    let mut type_lines: Vec<String> = Vec::new();
    let mut section_parts: Vec<String> = Vec::new();
    for type_name in type_names {
        if let Some(spec) = settings.kinds.summary_type(type_name) {
            type_lines.push(format!("- {} : {}", type_name, spec.meaning));
            section_parts.push(format!("{} = {}", type_name, spec.sections.join(" | ")));
        }
    }
    template
        .trim_end_matches('\n')
        .replace("{types}", &type_lines.join("\n"))
        .replace("{sections}", &section_parts.join(", "))
        .replace("{max_concepts}", &settings.summary.max_concepts_per_doc.to_string())
}

//------------------------------------------------------------------
// 응답 JSON 스키마 (서버가 response_format 을 받을 때만 쓰임)
//------------------------------------------------------------------
fn concept_schema(type_names: &[String]) -> Value {
    json!({
        "type": "object",
        "properties": {"concepts": {"type": "array", "items": {
            "type": "object",
            "properties": {
                "type": {"type": "string", "enum": type_names},
                "title": {"type": "string"}, "description": {"type": "string"},
                "tags": {"type": "array", "items": {"type": "string"}}, "category": {"type": "string"},
                "claims": {"type": "array", "items": {"type": "object", "properties": {
                    "section": {"type": "string"}, "text": {"type": "string"},
                    "quote": {"type": "string"}, "article": {"type": "string"}},
                    "required": ["section", "text", "quote", "article"]}},
            },
            "required": ["type", "title", "description", "claims"]}}},
        "required": ["concepts"],
    })
}

//------------------------------------------------------------------
// JSON 줄 안의 이스케이프 안 된 따옴표 고치기
// => '"quote": ""동호회"라 함은 …",' 처럼 값 안에 " 가 그대로 있으면 \" 로 바꾼다 (한 줄에 키 하나인 꼴만)
//------------------------------------------------------------------
pub fn repair_inner_quotes(json_text: &str) -> String {
    let mut repaired_lines: Vec<String> = Vec::new();
    for line in json_text.split('\n') {
        let captures = match JSON_LINE.captures(line) {
            Some(captures) => captures,
            None => {
                repaired_lines.push(line.to_string());
                continue;
            }
        };
        // 앞에 \ 가 없는 " → \"
        let mut inner = String::new();
        let mut previous: Option<char> = None;
        for ch in captures[2].chars() {
            if ch == '"' && previous != Some('\\') {
                inner.push('\\');
            }
            inner.push(ch);
            previous = Some(ch);
        }
        repaired_lines.push(format!("{}{}{}", &captures[1], inner, &captures[3]));
    }
    repaired_lines.join("\n")
}

//------------------------------------------------------------------
// 답 글에서 JSON 꺼내기 => ```json 울타리 · 앞뒤 설명이 붙어도 첫 '{' ~ 마지막 '}' 를 읽는다
// -out: Ok(객체) | Err('empty' | 'no_json' | 'json:…' | 'not_object')
//------------------------------------------------------------------
pub fn parse_json_content(content: &str) -> Result<Map<String, Value>, String> {
    let stripped = py_strip(content);
    if stripped.is_empty() {
        return Err("empty".to_string());
    }
    let without_start = FENCE_START.replace(stripped, "").to_string();
    let text = FENCE_END.replace(&without_start, "").to_string();
    let start = text.find('{');
    let end = text.rfind('}');
    let json_text = match (start, end) {
        (Some(start), Some(end)) if end > start => text[start..=end].to_string(),
        _ => return Err("no_json".to_string()),
    };
    let parsed = match serde_json::from_str::<Value>(&json_text) {
        Ok(value) => value,
        Err(first_error) => match serde_json::from_str::<Value>(&repair_inner_quotes(&json_text)) {
            Ok(value) => value,
            Err(_) => return Err(format!("json:{}", first_error)),
        },
    };
    match parsed {
        Value::Object(map) => Ok(map),
        _ => Err("not_object".to_string()),
    }
}

//------------------------------------------------------------------
// 단위 하나 (LLM 입력용) — 번호 A1, A2 … 를 붙인다
//------------------------------------------------------------------
#[derive(Debug, Clone)]
struct Article {
    id: String,       // 'A1'
    rel_path: String, // 단위 파일 경로
    label: String,    // '1 적용대상'
    text: String,     // 본문 마크다운
}

fn collect_articles(document: &DocumentStructure) -> Vec<Article> {
    let mut articles: Vec<Article> = Vec::new();
    for (index, unit) in document.units.iter().enumerate() {
        articles.push(Article {
            id: format!("A{}", index + 1),
            rel_path: document.unit_rel_path(unit),
            label: unit.label(),
            text: unit.body_md.clone(),
        });
    }
    articles
}

//------------------------------------------------------------------
// 단위들을 글자 수 상한에 맞춰 묶기 (긴 문서는 여러 번 부른다)
//------------------------------------------------------------------
fn batch_articles(articles: &[Article], max_chars: usize) -> Vec<Vec<Article>> {
    let mut batches: Vec<Vec<Article>> = Vec::new();
    let mut current: Vec<Article> = Vec::new();
    let mut current_chars = 0usize;
    for article in articles {
        let article_chars = char_len(&article.text) + char_len(&article.label) + BATCH_OVERHEAD_CHARS;
        if !current.is_empty() && current_chars + article_chars > max_chars {
            batches.push(std::mem::take(&mut current));
            current_chars = 0;
        }
        current.push(article.clone());
        current_chars += article_chars;
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

//------------------------------------------------------------------
// 사용자 프롬프트 짜기
//------------------------------------------------------------------
fn build_user_prompt(document: &DocumentStructure, batch: &[Article], known_titles: &[String]) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("[규정] {}", document.name));
    if !document.effective_date.is_empty() {
        lines.push(format!("[시행일] {}", document.effective_date));
    }
    if !known_titles.is_empty() {
        let shown: Vec<String> = known_titles.iter().take(MAX_KNOWN_TITLES).cloned().collect();
        lines.push(format!("[이미 있는 개념] {}", shown.join(", ")));
    }
    lines.push(String::new());
    lines.push("[조항]".to_string());
    for article in batch {
        lines.push(format!("=== {} | {} ===", article.id, article.label));
        lines.push(article.text.clone());
        lines.push(String::new());
    }
    lines.push("위 조항에서 개념을 뽑아 JSON 하나로만 답하라.".to_string());
    lines.join("\n")
}

//------------------------------------------------------------------
// 캐시 키 = 프롬프트 판 + 모델 + 단위 글 (이미 있는 개념 목록은 빼서 앞 문서가 바뀌어도 캐시가 살아 있게)
// => Python json.dumps(ensure_ascii=False) 와 같은 글의 sha256 앞 16자 — 옛 캐시를 그대로 씀
//------------------------------------------------------------------
fn cache_key(prompt_version: &str, model: &str, document: &DocumentStructure, batch: &[Article]) -> String {
    let mut article_rows: Vec<Value> = Vec::new();
    for article in batch {
        article_rows.push(json!([article.id, article.label, article.text]));
    }
    let key_source = json!({"v": prompt_version, "model": model, "name": document.name,
                            "date": document.effective_date, "articles": article_rows});
    let digest = sha256_hex(pyjson::dumps(&key_source).as_bytes());
    digest[..16].to_string()
}

//------------------------------------------------------------------
// [bong][2026-12-10] JSON 이 끝나지 않고 끊긴 오류인지 (출력 토큰 한도에 걸린 답)
// -in : error = 'parse:json:EOF while parsing a list at line 536 column 5' 같은 글
//------------------------------------------------------------------
pub fn is_truncated_error(error: &str) -> bool {
    error.contains("EOF while parsing")
}

//------------------------------------------------------------------
// 묶음 하나 LLM 호출 (캐시 우선)
// -out: (data:Option<Map>, error:String, from_cache:bool)
//------------------------------------------------------------------
#[allow(clippy::too_many_arguments)]
fn call_batch(
    backend: &mut dyn LlmBackend,
    settings: &SummarySettings,
    document: &DocumentStructure,
    batch: &[Article],
    batch_label: &str, // [bong][2026-12-10] '0' · '1' … , 나눈 묶음은 '0a' · '0b'
    known_titles: &[String],
    system_prompt: &str,
    schema: &Value,
    cache_dir: &Path,
    force: bool,
) -> (Option<Map<String, Value>>, String, bool) {
    let key = cache_key(&settings.prompt_version, &backend.model_name(), document, batch);
    let cache_path = cache_dir.join(format!("{}__{}__{}.json", document.doc_slug, batch_label, key));
    let bad_path = cache_dir.join(format!("{}__{}__{}.bad.txt", document.doc_slug, batch_label, key));

    // 1) 캐시
    if cache_path.is_file() && !force {
        if let Ok(text) = read_text(&cache_path) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text) {
                return (Some(map), String::new(), true);
            }
        }
    }
    // 2) 예전에 JSON 이 깨져 남긴 답이 있으면 고쳐 읽기부터 (LLM 을 다시 부르지 않게)
    if bad_path.is_file() && !force {
        if let Ok(text) = read_text(&bad_path) {
            match parse_json_content(&text) {
                Ok(mut data) => {
                    data.insert("_repaired".to_string(), json!(true));
                    let _ = write_text(&cache_path, &serde_json::to_string_pretty(&Value::Object(data.clone())).unwrap_or_default());
                    let _ = std::fs::remove_file(&bad_path);
                    return (Some(data), String::new(), true);
                }
                Err(parse_error) => {
                    // [bong][2026-12-10] 예전 답이 출력 한도로 끊긴 것이면 다시 불러도 또 끊김 → 바로 알려 묶음을 나누게
                    let message = format!("parse:{}", parse_error);
                    if is_truncated_error(&message) {
                        return (None, message, true);
                    }
                }
            }
        }
    }

    // 3) 부르기
    let messages = json!([
        {"role": "system", "content": format!("{}\n\n[번들 읽는 법]\n{}", system_prompt, settings.kinds.agents_text)},
        {"role": "user", "content": build_user_prompt(document, batch, known_titles)},
    ]);
    let start_time = Instant::now();
    let mut content = match backend.chat(&messages, Some(schema)) {
        Ok(content) => content,
        Err(error) => return (None, error, false),
    };
    let mut parsed = parse_json_content(&content);
    // [bong][2026-12-10] 답이 중간에 끊긴 것(출력 한도)은 다시 물어도 또 끊기므로 다시 묻지 않음 → 부른 쪽이 묶음을 나눔
    let is_truncated = matches!(&parsed, Err(parse_error) if is_truncated_error(parse_error));
    if let (Err(parse_error), false) = (&parsed, is_truncated) {
        // 한 번 더 — 앞 답과 오류를 보여 주고 JSON 만 다시 달라고 함
        let mut retry_messages = messages.as_array().cloned().unwrap_or_default();
        retry_messages.push(json!({"role": "assistant", "content": content}));
        retry_messages.push(json!({"role": "user", "content": format!(
            "JSON 문법 오류({}). 글 안의 따옴표는 \\\" 로 이스케이프해서 같은 내용을 올바른 JSON 하나로만 다시 답하라.", parse_error)}));
        if let Ok(retry_content) = backend.chat(&Value::Array(retry_messages), Some(schema)) {
            content = retry_content;
            parsed = parse_json_content(&content);
        }
    }
    match parsed {
        Ok(mut data) => {
            let elapsed = (start_time.elapsed().as_secs_f64() * 10.0).round() / 10.0;
            data.insert("_elapsed_sec".to_string(), json!(elapsed));
            let _ = write_text(&cache_path, &serde_json::to_string_pretty(&Value::Object(data.clone())).unwrap_or_default());
            (Some(data), String::new(), false)
        }
        Err(parse_error) => {
            let _ = write_text(&bad_path, &content); // 원래 답을 남겨 무엇이 잘못됐는지 볼 수 있게
            (None, format!("parse:{}", parse_error), false)
        }
    }
}

//------------------------------------------------------------------
// 받아들인 주장 하나
//------------------------------------------------------------------
#[derive(Debug, Clone)]
struct KeptClaim {
    section: String,
    text: String,
    quote: String,
    unit_rel_path: String,
    unit_label: String,
}

//------------------------------------------------------------------
// 받아들인 개념 하나 (문서 하나 몫)
//------------------------------------------------------------------
#[derive(Debug, Clone)]
struct Contribution {
    type_name: String,
    title: String,
    description: String,
    tags: Vec<String>,
    category: String,
    claims: Vec<KeptClaim>,
    doc_rel_path: String,
    doc_display: String,
    doc_domain: String, // [bong][2026-12-10] 문서 주제 (요약 개념이 태그로 물려받음)
}

//------------------------------------------------------------------
// LLM 개념 하나를 검사해서 받아들일 주장만 남기기
// -out: (Option<Contribution>, drop_reasons)
//------------------------------------------------------------------
fn accept_concept(
    raw: &Map<String, Value>,
    articles: &BTreeMap<String, Article>,
    allowed_types: &[String],
    kinds: &KindTable,
) -> (Option<Contribution>, Vec<String>) {
    let mut drop_reasons: Vec<String> = Vec::new();
    let type_name = py_strip(&value_text(raw.get("type"))).to_string();
    let title = py_strip(&value_text(raw.get("title"))).to_string();
    let type_spec = kinds.summary_type(&type_name);
    if !allowed_types.contains(&type_name) || type_spec.is_none() || title.is_empty() {
        return (None, vec!["bad_type_or_title".to_string()]);
    }
    let type_spec = type_spec.unwrap();

    // 1) 주장마다 인용 검사
    let mut kept: Vec<KeptClaim> = Vec::new();
    let raw_claims: Vec<Value> = match raw.get("claims") {
        Some(Value::Array(list)) => list.clone(),
        _ => Vec::new(),
    };
    for claim in &raw_claims {
        let claim = match claim {
            Value::Object(map) => map,
            _ => {
                drop_reasons.push("bad_claim".to_string());
                continue;
            }
        };
        let article_id = py_strip(&value_text(claim.get("article"))).to_uppercase();
        let article = match articles.get(&article_id) {
            Some(article) => article,
            None => {
                drop_reasons.push("unknown_article".to_string());
                continue;
            }
        };
        let text = py_strip(&value_text(claim.get("text"))).to_string();
        let quote = py_strip(&value_text(claim.get("quote"))).to_string();
        let (ok, reason) = check_claim(&text, &quote, &article.text);
        if !ok {
            drop_reasons.push(reason.split(':').next().unwrap_or("").to_string());
            continue;
        }
        let raw_section = value_text(claim.get("section"));
        let mut section = py_strip(if raw_section.is_empty() { OTHER_SECTION } else { &raw_section }).to_string();
        if !type_spec.sections.contains(&section) {
            section = OTHER_SECTION.to_string();
        }
        kept.push(KeptClaim { section, text, quote, unit_rel_path: article.rel_path.clone(), unit_label: article.label.clone() });
    }
    if kept.is_empty() {
        drop_reasons.push("no_claims_left".to_string());
        return (None, drop_reasons);
    }

    // 2) 태그 · category
    let mut tags: Vec<String> = Vec::new();
    if let Some(Value::Array(raw_tags)) = raw.get("tags") {
        for tag in raw_tags {
            if let Value::String(tag) = tag {
                let trimmed = py_strip(tag);
                if !trimmed.is_empty() {
                    tags.push(trimmed.to_string());
                }
            }
        }
    }
    let mut category = py_strip(&value_text(raw.get("category"))).to_string();
    if !type_spec.categories.contains(&category) {
        category = String::new();
    }
    let contribution = Contribution {
        type_name,
        title,
        description: py_strip(&value_text(raw.get("description"))).to_string(),
        tags,
        category,
        claims: kept,
        doc_rel_path: String::new(),
        doc_display: String::new(),
        doc_domain: String::new(),
    };
    (Some(contribution), drop_reasons)
}

//------------------------------------------------------------------
// 보고 숫자 하나 늘리기
//------------------------------------------------------------------
fn bump(map: &mut Map<String, Value>, key: &str, amount: u64) {
    let current = map.get(key).and_then(|value| value.as_u64()).unwrap_or(0);
    map.insert(key.to_string(), json!(current + amount));
}

//------------------------------------------------------------------
// 요약 개념 단계 (진입점)
// -in : documents = 문서 구조들, structure_drafts = 구조 개념 (판 잇기 끝난 것)
// -in : backend = LLM, cache_dir = '<캐시>/llm', force = 캐시 무시
// -out: Ok(SummaryOutput)
//------------------------------------------------------------------
#[allow(clippy::too_many_arguments)]
pub fn generate_summary_concepts(
    documents: &[DocumentStructure],
    structure_drafts: &[ConceptDraft],
    settings: &SummarySettings,
    backend: &mut dyn LlmBackend,
    cache_dir: &Path,
    force: bool,
    progress: &mut ProgressFn,
) -> Result<SummaryOutput, String> {
    // 1) 문서 경로 → 상태 (옛 판 판단)
    let mut status_by_path: BTreeMap<String, String> = BTreeMap::new();
    for draft in structure_drafts {
        let status = value_text(draft.meta.get("status"));
        status_by_path.insert(draft.rel_path.clone(), if status.is_empty() { "stable".to_string() } else { status });
    }

    // 2) 요약 대상 문서 (종류 표에서 summary 가 있는 종류)
    let targets: Vec<&DocumentStructure> = documents.iter().filter(|document| !document.spec.summary.is_empty()).collect();

    let mut contributions: Vec<((String, String), Vec<Contribution>)> = Vec::new(); // (type, slug) → 기여 (나온 순서)
    let mut known_titles: Vec<String> = Vec::new(); // 'Benefit:경조금' — 뒤 문서가 같은 이름을 쓰게
    let mut report = Map::new();
    for key in ["claims_kept", "claims_dropped", "calls", "cache_hits"] {
        report.insert(key.to_string(), json!(0));
    }
    let mut drop_reasons = Map::new();
    let mut errors: Vec<Value> = Vec::new();
    let mut per_document = Map::new();

    for (position, document) in targets.iter().enumerate() {
        let allowed_types = document.spec.summary.clone();
        let system_prompt = build_system_prompt(settings, &allowed_types);
        let schema = concept_schema(&allowed_types);
        let articles = collect_articles(document);
        let mut articles_by_id: BTreeMap<String, Article> = BTreeMap::new();
        for article in &articles {
            articles_by_id.insert(article.id.clone(), article.clone());
        }
        let batches = batch_articles(&articles, settings.summary.max_input_chars);
        let mut document_stats = Map::new();
        for key in ["concepts", "kept", "dropped"] {
            document_stats.insert(key.to_string(), json!(0));
        }

        //==============================================================
        // [bong][2026-12-10] 남은 묶음 줄 — 답이 끊긴 묶음은 반으로 나눠 맨 앞에 다시 넣음
        // => 취업규칙 새판(조문 74개) 한 묶음의 답이 출력 한도에 걸려 요약 개념이 통째로 빠졌던 것
        // => 끊기지 않은 묶음은 이름 '0' · '1' … 과 캐시가 그대로 (예전 캐시 · golden 유지)
        //==============================================================
        let batch_count = batches.len();
        let mut pending: VecDeque<(String, Vec<Article>)> = VecDeque::new();
        for (batch_index, batch) in batches.into_iter().enumerate() {
            pending.push_back((batch_index.to_string(), batch));
        }
        while let Some((batch_label, batch)) = pending.pop_front() {
            let event = json!({"stage": "summary", "done": position, "total": targets.len(),
                               "file": document.doc_rel_path(), "batch": batch_label, "batches": batch_count});
            if !progress(&event) {
                return Err("cancelled".to_string());
            }
            let (data, error, from_cache) = call_batch(
                backend, settings, document, &batch, &batch_label, &known_titles, &system_prompt, &schema, cache_dir, force,
            );
            bump(&mut report, "calls", 1);
            if from_cache {
                bump(&mut report, "cache_hits", 1);
            }
            let data = match data {
                Some(data) => data,
                None => {
                    // 끊긴 답이고 단위가 둘 이상이면 반으로 나눠 다시
                    let can_split = is_truncated_error(&error) && batch.len() >= 2;
                    if can_split {
                        let middle = batch.len() / 2;
                        let first_half: Vec<Article> = batch[..middle].to_vec();
                        let second_half: Vec<Article> = batch[middle..].to_vec();
                        pending.push_front((format!("{}b", batch_label), second_half));
                        pending.push_front((format!("{}a", batch_label), first_half));
                        bump(&mut report, "batch_splits", 1);
                        continue;
                    }
                    errors.push(json!(format!("{}#{}: {}", document.doc_rel_path(), batch_label, error)));
                    continue;
                }
            };
            let raw_concepts: Vec<Value> = match data.get("concepts") {
                Some(Value::Array(list)) => list.clone(),
                _ => Vec::new(),
            };
            for raw in raw_concepts.iter().take(MAX_CONCEPTS_PER_CALL) {
                let raw = match raw {
                    Value::Object(map) => map,
                    _ => continue,
                };
                let (accepted, reasons) = accept_concept(raw, &articles_by_id, &allowed_types, settings.kinds);
                for reason in &reasons {
                    if reason != "no_claims_left" {
                        bump(&mut drop_reasons, reason, 1);
                        bump(&mut report, "claims_dropped", 1);
                        bump(&mut document_stats, "dropped", 1);
                    }
                }
                let mut accepted = match accepted {
                    Some(accepted) => accepted,
                    None => {
                        if reasons.iter().any(|reason| reason == "no_claims_left") {
                            bump(&mut drop_reasons, "concept_dropped", 1);
                        }
                        continue;
                    }
                };
                bump(&mut report, "claims_kept", accepted.claims.len() as u64);
                bump(&mut document_stats, "kept", accepted.claims.len() as u64);
                bump(&mut document_stats, "concepts", 1);
                accepted.doc_rel_path = document.doc_rel_path();
                accepted.doc_display = document.display_name();
                accepted.doc_domain = document.domain.clone();
                let key = (accepted.type_name.clone(), make_slug(&accepted.title));
                let title_label = format!("{}:{}", accepted.type_name, accepted.title);
                match contributions.iter_mut().find(|(existing, _)| *existing == key) {
                    Some((_, items)) => items.push(accepted),
                    None => contributions.push((key, vec![accepted])),
                }
                if !known_titles.contains(&title_label) {
                    known_titles.push(title_label);
                }
            }
        }
        per_document.insert(document.doc_rel_path(), Value::Object(document_stats));
    }

    // 3) 합쳐서 개념 파일 내용으로
    let mut concepts: Vec<ConceptDraft> = Vec::new();
    for ((type_name, slug), items) in &contributions {
        concepts.push(render_summary_concept(type_name, slug, items, &status_by_path, settings));
    }
    report.insert("drop_reasons".to_string(), Value::Object(drop_reasons));
    report.insert("errors".to_string(), Value::Array(errors));
    report.insert("per_document".to_string(), Value::Object(per_document));
    let _ = write_text(&cache_dir.join("last_report.json"), &serde_json::to_string_pretty(&Value::Object(report.clone())).unwrap_or_default());
    Ok(SummaryOutput { concepts, report })
}

//------------------------------------------------------------------
// 합친 기여들을 개념 파일 하나로
//------------------------------------------------------------------
fn render_summary_concept(
    type_name: &str,
    slug: &str,
    items: &[Contribution],
    status_by_path: &BTreeMap<String, String>,
    settings: &SummarySettings,
) -> ConceptDraft {
    let type_spec = settings.kinds.summary_type(type_name).unwrap();
    let host = settings.host;
    let rel_path = format!("{}/{}.md", type_spec.folder, slug);
    let first = &items[0];

    // 1) 출처 = 인용한 단위마다 하나 (a1, a2 …), 인용문은 x-…-quotes 에
    let mut source_ids: Vec<(String, String)> = Vec::new(); // 단위 경로 → 각주 id (나온 순서)
    let mut sources: Vec<Map<String, Value>> = Vec::new();
    let mut quotes = Map::new();
    for item in items {
        for claim in &item.claims {
            let existing = source_ids.iter().find(|(path, _)| *path == claim.unit_rel_path).map(|(_, id)| id.clone());
            let footnote_id = match existing {
                Some(id) => id,
                None => {
                    let id = format!("a{}", source_ids.len() + 1);
                    source_ids.push((claim.unit_rel_path.clone(), id.clone()));
                    let mut source = Map::new();
                    source.insert("id".into(), json!(id));
                    source.insert("resource".into(), json!(format!("/{}", claim.unit_rel_path)));
                    source.insert("title".into(), json!(format!("{} {}", item.doc_display, claim.unit_label)));
                    sources.push(source);
                    id
                }
            };
            let list = quotes.entry(footnote_id).or_insert_with(|| json!([]));
            let list = list.as_array_mut().unwrap();
            if !list.contains(&json!(claim.quote)) {
                list.push(json!(claim.quote));
            }
        }
    }
    let footnote_of = |unit_rel_path: &str| -> String {
        source_ids.iter().find(|(path, _)| path == unit_rel_path).map(|(_, id)| id.clone()).unwrap_or_default()
    };

    // 2) 본문 — 문서가 하나면 절만, 여럿이면 문서별 '#' 아래 '##' 절
    let multiple = items.len() > 1;
    let mut parts: Vec<String> = Vec::new();
    for item in items {
        let mut section_lines: Vec<String> = Vec::new();
        for section in &type_spec.sections {
            let mut claim_lines: Vec<String> = Vec::new();
            for claim in &item.claims {
                if &claim.section != section {
                    continue;
                }
                let line = format!("- {}[^{}]", claim.text, footnote_of(&claim.unit_rel_path));
                if !claim_lines.contains(&line) {
                    claim_lines.push(line);
                }
            }
            if !claim_lines.is_empty() {
                let heading = if multiple { "##" } else { "#" };
                section_lines.push(format!("{} {}\n\n{}", heading, section, claim_lines.join("\n")));
            }
        }
        if multiple {
            parts.push(format!("# {}\n\n{}", item.doc_display, section_lines.join("\n\n")));
        } else {
            parts.extend(section_lines);
        }
    }
    let mut basis_lines: Vec<String> = Vec::new();
    let mut footnote_lines: Vec<String> = Vec::new();
    for source in &sources {
        let title = value_text(source.get("title"));
        basis_lines.push(format!("* [{}](<{}>)", title, value_text(source.get("resource"))));
        footnote_lines.push(format!("[^{}]: {}.", value_text(source.get("id")), title));
    }
    parts.push(format!("# 근거\n\n{}", basis_lines.join("\n")));
    let body = format!("{}\n\n{}", parts.join("\n\n"), footnote_lines.join("\n"));

    // 3) 앞머리
    let mut tags: Vec<String> = Vec::new();
    for item in items {
        for tag in &item.tags {
            if !tags.contains(tag) && tags.len() < MAX_TAGS {
                tags.push(tag.clone());
            }
        }
    }
    // [bong][2026-12-10] 기여한 문서의 주제도 태그로 (주제가 없으면 그대로)
    for item in items {
        if !item.doc_domain.is_empty() && !tags.contains(&item.doc_domain) && tags.len() < MAX_TAGS {
            tags.push(item.doc_domain.clone());
        }
    }
    let mut documents_linked: Vec<String> = Vec::new();
    for item in items {
        let doc_link = format!("/{}", item.doc_rel_path);
        if !documents_linked.contains(&doc_link) {
            documents_linked.push(doc_link);
        }
    }
    // 기여한 문서가 모두 옛 판이면 이 개념도 옛 판 (현재 지식 필터에서 빠짐)
    let all_deprecated = items.iter().all(|item| status_by_path.get(&item.doc_rel_path).map(|status| status.as_str()) == Some("deprecated"));
    let description = if first.description.is_empty() { first.title.clone() } else { first.description.clone() };
    let mut meta = Map::new();
    meta.insert("type".into(), json!(type_name));
    meta.insert("title".into(), json!(first.title));
    meta.insert("description".into(), json!(description));
    meta.insert("tags".into(), json!(tags));
    meta.insert("sources".into(), Value::Array(sources.into_iter().map(Value::Object).collect()));
    meta.insert("status".into(), json!(if all_deprecated { "deprecated" } else { "draft" }));
    let category = items.iter().map(|item| item.category.clone()).find(|category| !category.is_empty()).unwrap_or_default();
    if !category.is_empty() {
        meta.insert(host.ext("category"), json!(category));
    }
    meta.insert(host.ext("regulations"), json!(documents_linked));
    meta.insert(host.ext("quotes"), Value::Object(quotes));
    ConceptDraft { rel_path, meta, body }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_repair() {
        let broken = "{\n \"quote\": \"\"동호회\"라 함은 모임\",\n \"x\": 1\n}";
        let data = parse_json_content(&format!("```json\n{}\n```", broken)).unwrap();
        assert_eq!(data.get("quote").unwrap(), "\"동호회\"라 함은 모임");
        assert_eq!(parse_json_content("").unwrap_err(), "empty");
    }
}
