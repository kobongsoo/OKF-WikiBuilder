//----------------------------------------------------------------------
// ④ 구조 계획 (설계서 4.3 · 4.4) — LLM 이 요약표를 보고 종류 · 제목 · 시행일 · 주제 · 단위 · 장 표시를 고른다
// - 고르는 값은 모두 닫힌 목록 (kind · domain · marker), 보기는 블록 번호(L0012)
// - 코드가 검사한다 : 목록 값 · 보기 번호 · 제목 · 날짜가 원문에 있는지 · 끊기는지 · 덮는지 · 장 순서
// - 다시 묻기는 한 번. 그래도 안 되면 규칙 판정기 (지금 번들보다 나빠지지 않음)
// - 계획대로 끊을 때 본문은 원문 블록 그대로 옮긴다 (structure.rs 의 공통 처리)
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let outcome = plan_document(&mut backend, &source, &parse_result, &card, &settings, &cache_dir, false);
// let document = apply_plan(&source, &parse_result, &outcome.plan.unwrap(), kinds);
//--------------------------------------------------------------------------------

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::Path;

use crate::kinds::KindTable;
use crate::llm::LlmBackend;
use crate::markers::{parse_line_id, MarkerFamily};
use crate::model::{read_text, value_text, write_text};
use crate::options::{DomainList, PlanOptions};
use crate::rule::{blocks_of, new_document, settle_date_and_slug};
use crate::sources::{parse_source_name, SourceFile};
use crate::structure::{
    block_page, block_text, block_type, finish_units, looks_like_toc_line, normalize_chapter, plain_text_of,
    split_heading, split_into_case_units, split_into_units_with, Block, DocumentStructure, Unit, CHAPTER_HEADING,
    MIN_PREAMBLE_CHARS, PREAMBLE_TITLE, WHOLE_TITLE,
};
use crate::text::{char_len, nfc, sha256_hex, take_chars};

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
pub const PLAN_PROMPT_VERSION: &str = "plan-p2"; // [bong][2026-12-10] p2 : decimal 꼴 추가 // 박힌 계획 프롬프트 판
const BUILTIN_PLAN_PROMPT: &str = include_str!("../../../prompts/plan.ko.txt");
const UNIT_TITLE_CHARS: usize = 60; // 단위 제목(파일 이름 재료) 최대 글자 수
static SPACES: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+").unwrap());
static APPENDIX_HEADING: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*[\[(<]?\s*(부\s*칙|별\s*첨|별\s*표|부\s*록)").unwrap());
static ISO_DATE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(\d{4})-(\d{2})-(\d{2})$").unwrap());

//------------------------------------------------------------------
// 계획 하나 (검사를 통과한 것)
//------------------------------------------------------------------
#[derive(Debug, Clone)]
pub struct Plan {
    pub kind: String,
    pub title: String,
    pub effective_date: String,
    pub domain: String,
    pub unit: MarkerFamily,
    pub chapters: Vec<MarkerFamily>,
    pub summary: bool,
    pub reason: String,
}

//------------------------------------------------------------------
// 계획 단계 설정 묶음
//------------------------------------------------------------------
pub struct PlanSettings<'a> {
    pub kinds: &'a KindTable,
    pub domains: Option<&'a DomainList>,
    pub options: &'a PlanOptions,
    pub prompt_text: String,    // 비면 박힌 것
    pub prompt_version: String, // 캐시 키 · 잠금 파일에 남김
}

//------------------------------------------------------------------
// 계획 결과
//------------------------------------------------------------------
#[derive(Debug, Default)]
pub struct PlanOutcome {
    pub plan: Option<Plan>,     // None 이면 규칙으로
    pub warnings: Vec<String>,  // 사람이 볼 경고
    pub reasons: Vec<String>,   // 마지막 검사 실패 이유 (규칙으로 갔을 때)
    pub from_cache: bool,
    pub calls: usize,           // 이번에 부른 LLM 수
}

//######################################################################################################
// 계획대로 끊기
//######################################################################################################

//------------------------------------------------------------------
// 쪽마다 한 단위 (pptx 슬라이드 포함) — 제목 = 그 쪽 첫 제목, 없으면 첫 줄
//------------------------------------------------------------------
fn split_by_page(blocks: &[Block]) -> Vec<Unit> {
    let mut units: Vec<Unit> = Vec::new();
    let mut current_page: Option<i64> = None;
    for block in blocks {
        if block_type(block) == "header" {
            continue;
        }
        let page = block_page(block);
        let starts_new = units.is_empty() || (page.is_some() && page != current_page);
        if starts_new {
            let label = match page {
                Some(number) => format!("{}쪽", number),
                None => WHOLE_TITLE.to_string(),
            };
            units.push(Unit::new("", &label, "", ""));
            current_page = page;
        }
        units.last_mut().unwrap().blocks.push(block.clone());
    }
    // 제목 = 그 쪽 첫 제목, 없으면 첫 글
    for unit in units.iter_mut() {
        let heading = unit.blocks.iter().find(|block| block_type(block) == "heading").map(block_text);
        let first_text = unit.blocks.iter().map(block_text).find(|text| !text.is_empty());
        let candidate = match heading.or(first_text) {
            Some(text) => take_chars(&text, UNIT_TITLE_CHARS),
            None => String::new(),
        };
        if !candidate.trim().is_empty() {
            unit.number = unit.title.clone(); // '3쪽'
            unit.title = candidate.trim().to_string();
        }
    }
    units
}

//------------------------------------------------------------------
// 글 꼴 표시로 끊기 (numbered · korean_order · roman · circled · chapter …)
// => 장 표시는 단계마다 가장 최근 장 이름을 쌓아 'Ⅲ … > 2. … > 나. …'
//------------------------------------------------------------------
fn split_by_text_marker(blocks: &[Block], unit_marker: &MarkerFamily, chapter_markers: &[MarkerFamily]) -> Vec<Unit> {
    let mut units: Vec<Unit> = Vec::new();
    let mut preamble_blocks: Vec<Block> = Vec::new();
    let mut chapter_path: Vec<String> = vec![String::new(); chapter_markers.len()];
    //==============================================================
    // [bong][2026-12-10] 그 꼴의 제목 블록이 있으면 제목만 단위로 (본문 속 '1.' 목록 항목까지 자르지 않게)
    // => 동호회규정이 numbered 로 17 → 48 단위로 잘게 쪼개졌던 것
    //==============================================================
    let headings_only = blocks.iter().any(|block| block_type(block) == "heading" && unit_marker.matches(block));
    let chapter_headings_only: Vec<bool> = chapter_markers
        .iter()
        .map(|marker| blocks.iter().any(|block| block_type(block) == "heading" && marker.matches(block))) // 장 표시마다 같은 규칙
        .collect();
    for block in blocks {
        let kind = block_type(block);
        let text = block_text(block);
        if kind == "header" || kind == "toc" || looks_like_toc_line(&text) {
            continue; // 쪽 머리글 · 목차 줄은 버림
        }
        //-------------------------------------------------------------------
        let is_heading = kind == "heading";
        //-------------------------------------------------------------------
        // [bong][2026-12-10] '부칙' · '별첨' · '별표' · '부록' 제목은 늘 따로 단위 (부칙 시행일 · 서식이 앞 단위에 묻히지 않게)
        //-------------------------------------------------------------------
        if is_heading && APPENDIX_HEADING.is_match(&text) {
            let title = take_chars(text.trim(), UNIT_TITLE_CHARS);
            units.push(Unit::new("", &title, "", &text));
            continue;
        }
        let is_unit_start = unit_marker.matches(block) && (is_heading || !headings_only);
        if is_unit_start {
            let (number, title) = split_heading(&text);
            let title = if title.is_empty() { text.clone() } else { title };
            let chapter = chapter_path.iter().filter(|name| !name.is_empty()).cloned().collect::<Vec<String>>().join(" > ");
            let mut unit = Unit::new(&number, &take_chars(&title, UNIT_TITLE_CHARS), &chapter, &text);
            if kind != "heading" {
                unit.blocks.push(block.clone()); // 문단 · 목록 표시는 본문에도 남김 (글을 잃지 않게)
            }
            units.push(unit);
            continue;
        }
        //-------------------------------------------------------------------
        let chapter_level = chapter_markers
            .iter()
            .enumerate()
            .position(|(index, marker)| marker.matches(block) && (is_heading || !chapter_headings_only[index]));
        if let Some(level) = chapter_level {
            chapter_path[level] = take_chars(&normalize_chapter(&text), UNIT_TITLE_CHARS);
            for deeper in chapter_path.iter_mut().skip(level + 1) {
                deeper.clear(); // 아래 장은 새로
            }
            continue;
        }
        //-------------------------------------------------------------------
        match units.last_mut() {
            Some(unit) => unit.blocks.push(block.clone()),
            None => preamble_blocks.push(block.clone()),
        }
    }
    if char_len(&plain_text_of(&preamble_blocks)) >= MIN_PREAMBLE_CHARS {
        let mut preamble = Unit::new("", PREAMBLE_TITLE, "", "");
        preamble.blocks = preamble_blocks;
        units.insert(0, preamble);
    }
    units
}

//------------------------------------------------------------------
// 계획대로 단위 나누기
// -in : blocks, unit = 단위 표시, chapters = 장 표시들
// -out: Vec<Unit> (본문 · 파일 이름은 finish_units 전)
//------------------------------------------------------------------
pub fn split_by_plan(blocks: &[Block], unit: &MarkerFamily, chapters: &[MarkerFamily]) -> Vec<Unit> {
    match unit {
        //-------------------------------------------------------------------
        MarkerFamily::Whole => {
            let mut whole = Unit::new("", WHOLE_TITLE, "", "");
            whole.blocks = blocks.iter().filter(|block| block_type(block) != "header").cloned().collect();
            vec![whole]
        }
        //-------------------------------------------------------------------
        MarkerFamily::Page => split_by_page(blocks),
        //-------------------------------------------------------------------
        MarkerFamily::HeadingLevel(level) => split_into_units_with(blocks, false, Some(*level)).0,
        //-------------------------------------------------------------------
        MarkerFamily::Text(name) if name == "article" => split_into_units_with(blocks, true, None).0, // 조문 승격 · 장 처리 그대로
        //-------------------------------------------------------------------
        MarkerFamily::Text(name) if name == "case" || name == "q_number" => {
            // 사례집 공통 처리 (목차 줄 · 색인 되풀이 · 번호만 이어진 쪽 · 질문 꼬리)
            match split_into_case_units(blocks) {
                Some(units) => units,
                None => split_by_text_marker(blocks, unit, chapters),
            }
        }
        //-------------------------------------------------------------------
        MarkerFamily::Text(_) => split_by_text_marker(blocks, unit, chapters),
    }
}

//------------------------------------------------------------------
// 단위들이 본문 글자의 몇 %를 담는지 (머리글 · 목차 줄은 셈에서 뺌)
//------------------------------------------------------------------
pub fn coverage_of(units: &[Unit], blocks: &[Block]) -> f64 {
    let mut total = 0usize;
    for block in blocks {
        let kind = block_type(block);
        let text = block_text(block);
        if kind == "header" || kind == "toc" || looks_like_toc_line(&text) {
            continue;
        }
        total += char_len(&SPACES.replace_all(&text, ""));
    }
    if total == 0 {
        return 1.0;
    }
    let mut covered = 0usize;
    for unit in units {
        for block in &unit.blocks {
            covered += char_len(&SPACES.replace_all(&block_text(block), ""));
        }
        covered += char_len(&SPACES.replace_all(&unit.heading, "")); // 단위 제목 줄도 담은 것으로
    }
    f64::min(1.0, covered as f64 / total as f64)
}

//------------------------------------------------------------------
// 계획으로 문서 구조 만들기 (검사 없이 — 검사는 check_answer, 잠금 계획도 이것으로)
//------------------------------------------------------------------
pub fn apply_plan(source: &SourceFile, parse_result: &Map<String, Value>, plan: &Plan, kinds: &KindTable, plan_source: &str) -> DocumentStructure {
    let mut document = new_document(source, parse_result, kinds);
    let blocks = blocks_of(parse_result);
    let mut units = split_by_plan(&blocks, &plan.unit, &plan.chapters);
    finish_units(&mut units);
    document.kind = plan.kind.clone();
    document.spec = kinds.spec(&plan.kind);
    if !plan.summary {
        document.spec.summary.clear();
    }
    if !plan.title.trim().is_empty() {
        document.name = plan.title.trim().to_string();
    }
    document.domain = plan.domain.clone();
    document.units = units;
    document.plan_source = plan_source.to_string();
    document.unit_marker = plan.unit.name();
    //==============================================================
    // [bong][2026-12-10] 시행일 순서 : 파일 이름 날짜 → (판이 있는 종류) 부칙의 마지막 날짜 → LLM 값
    // => LLM 은 본문의 '제정' 날짜를 고르기 쉬워 옛판 · 새판이 같은 날짜가 되어 새판이 빠지는 일이 있었음
    //==============================================================
    let (_, file_date) = parse_source_name(&source.file_name);
    if !file_date.is_empty() {
        settle_date_and_slug(&mut document, &file_date);
    } else {
        let warning_count = document.warnings.len();
        settle_date_and_slug(&mut document, "");
        let has_rule_date = !document.effective_date.is_empty();
        if !has_rule_date && !plan.effective_date.is_empty() {
            document.warnings.truncate(warning_count); // '시행일을 찾지 못함' 경고는 LLM 값으로 채웠으니 뺌
            settle_date_and_slug(&mut document, &plan.effective_date);
        }
    }
    document
}

//######################################################################################################
// LLM 답 검사
//######################################################################################################

//------------------------------------------------------------------
// 띄어쓰기 없앤 NFC 글 (제목이 원문에 있는지 볼 때)
//------------------------------------------------------------------
fn squeeze(text: &str) -> String {
    let without_underscores = nfc(text).replace('_', " "); // [bong][2026-12-10] 파일 이름의 '_' 는 띄어쓰기로 봄
    SPACES.replace_all(&without_underscores, "").to_string()
}

//------------------------------------------------------------------
// 날짜가 파일 이름 · 본문에 날짜 꼴로 있는지 ('2012-01-01' ↔ '2012. 1. 1.' · '2012년 1월 1일' · '12.01.01')
//------------------------------------------------------------------
fn date_appears(date: &str, file_name: &str, body_text: &str) -> bool {
    let captures = match ISO_DATE.captures(date) {
        Some(captures) => captures,
        None => return false,
    };
    let (file_name_date_name, file_date) = parse_source_name(file_name);
    let _ = file_name_date_name;
    if file_date == date {
        return true;
    }
    let year: u32 = captures[1].parse().unwrap_or(0);
    let month: u32 = captures[2].parse().unwrap_or(0);
    let day: u32 = captures[3].parse().unwrap_or(0);
    let pattern = format!(r"{}\s*[.년\-/]\s*0?{}\s*[.월\-/]\s*0?{}(?:\D|$)", year, month, day);
    match Regex::new(&pattern) {
        Ok(regex) => regex.is_match(body_text) || regex.is_match(file_name),
        Err(_) => false,
    }
}

//------------------------------------------------------------------
// 보기 블록 번호들 확인 => 적어도 하나는 있고 꼴에 맞아야 함
// -out: Ok(()) | Err(이유)
//------------------------------------------------------------------
fn check_examples(marker: &MarkerFamily, examples: &[Value], blocks: &[Block], what: &str) -> Result<(), String> {
    if matches!(marker, MarkerFamily::Page | MarkerFamily::Whole) {
        return Ok(()); // 블록 하나로 정하는 꼴이 아님
    }
    let mut valid = 0usize;
    let mut bad: Vec<String> = Vec::new();
    for example in examples {
        let label = value_text(Some(example));
        let index = match parse_line_id(&label) {
            Some(index) if index < blocks.len() => index,
            _ => {
                bad.push(format!("{}(없는 번호)", label));
                continue;
            }
        };
        if marker.matches(&blocks[index]) {
            valid += 1;
        } else {
            bad.push(format!("{}('{}' 은 {} 꼴이 아님)", label, take_chars(&block_text(&blocks[index]), 30), marker.name()));
        }
    }
    if valid == 0 {
        return Err(format!("{} 보기 번호가 맞지 않음: {}", what, bad.join(", ")));
    }
    Ok(())
}

//------------------------------------------------------------------
// LLM 답 하나 검사
// -in : answer = LLM JSON, blocks · card = 문서, file_name = 원본 이름, rule_name · rule_date = 규칙 값
// -out: Ok((Plan, 경고)) | Err(다시 물을 이유들)
//------------------------------------------------------------------
pub fn check_answer(
    answer: &Map<String, Value>,
    blocks: &[Block],
    card: &Value,
    file_name: &str,
    settings: &PlanSettings,
) -> Result<(Plan, Vec<String>), Vec<String>> {
    let mut reasons: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let (rule_name, rule_date) = parse_source_name(file_name);

    // 1) 종류
    let kind = value_text(answer.get("kind")).trim().to_string();
    if settings.kinds.get(&kind).is_none() {
        reasons.push(format!("kind '{}' 는 목록에 없음 (목록: {})", kind, settings.kinds.kind_names().join(", ")));
    }

    // 2) 주제
    let mut domain = String::new();
    if let Some(domains) = settings.domains {
        let raw_domain = value_text(answer.get("domain"));
        match domains.resolve(&raw_domain) {
            Some(resolved) => domain = resolved,
            None => reasons.push(format!("domain '{}' 는 목록에 없음 (목록: {})", raw_domain, domains.names().join(", "))),
        }
    }

    // 3) 단위 표시 + 보기
    let unit_value = answer.get("unit").cloned().unwrap_or(Value::Null);
    let unit_name = value_text(unit_value.get("marker"));
    let unit_examples: Vec<Value> = unit_value.get("examples").and_then(|value| value.as_array()).cloned().unwrap_or_default();
    let unit_marker = match MarkerFamily::parse(&unit_name) {
        Ok(marker) => {
            if let Err(reason) = check_examples(&marker, &unit_examples, blocks, "unit") {
                reasons.push(reason);
            }
            Some(marker)
        }
        Err(error) => {
            reasons.push(format!("unit.{}", error));
            None
        }
    };

    // 4) 장 표시 + 보기 (순서가 안 맞는 장은 그 표시만 뺌)
    let mut chapter_markers: Vec<MarkerFamily> = Vec::new();
    if let Some(Value::Array(chapters)) = answer.get("chapters") {
        for chapter in chapters {
            let name = value_text(chapter.get("marker"));
            let examples: Vec<Value> = chapter.get("examples").and_then(|value| value.as_array()).cloned().unwrap_or_default();
            let marker = match MarkerFamily::parse(&name) {
                Ok(marker) => marker,
                Err(error) => {
                    reasons.push(format!("chapters.{}", error));
                    continue;
                }
            };
            if chapter_markers.contains(&marker) {
                continue; // [bong][2026-12-10] 같은 장 표시를 두 번 준 것은 조용히 하나로
            }
            if matches!(marker, MarkerFamily::Page | MarkerFamily::Whole) || Some(&marker) == unit_marker.as_ref() {
                warnings.push(format!("장 표시 {} 는 쓸 수 없어 뺌", marker.name()));
                continue;
            }
            if let Err(reason) = check_examples(&marker, &examples, blocks, "chapters") {
                reasons.push(reason);
                continue;
            }
            chapter_markers.push(marker);
        }
    }
    let mut nested: Vec<MarkerFamily> = Vec::new();
    let mut previous_first: Option<usize> = None;
    for marker in chapter_markers {
        let first = blocks.iter().position(|block| marker.matches(block));
        let is_nested = match (previous_first, first) {
            (Some(upper), Some(lower)) => lower > upper,
            (None, Some(_)) => true,
            _ => false,
        };
        if !is_nested {
            warnings.push(format!("장 표시 {} 가 위 장 안에 나오지 않아 뺌", marker.name()));
            continue;
        }
        previous_first = first;
        nested.push(marker);
    }

    // 5) 제목 — 파일 이름 · 메타 제목 · 첫 쪽에 있어야 (없으면 규칙 이름)
    let mut title = value_text(answer.get("title")).trim().to_string();
    let haystack = squeeze(&format!(
        "{} {} {}",
        file_name,
        value_text(card.get("meta_title")),
        value_text(card.get("first_page"))
    ));
    if title.is_empty() || !haystack.contains(&squeeze(&title)) {
        if !title.is_empty() {
            warnings.push(format!("제목 '{}' 이 원문에 없어 파일 이름 값 '{}' 을 씀", title, rule_name));
        }
        title = rule_name.clone();
    }

    // 6) 시행일 — 파일 이름 · 본문에 날짜로 있어야 (없으면 규칙 값)
    let mut effective_date = value_text(answer.get("effective_date")).trim().to_string();
    if !effective_date.is_empty() {
        let body_text: String = blocks.iter().map(block_text).collect::<Vec<String>>().join("\n");
        if !date_appears(&effective_date, file_name, &body_text) {
            warnings.push(format!("시행일 '{}' 이 원문에 없어 파일 이름 값 '{}' 을 씀", effective_date, rule_date));
            effective_date = rule_date.clone();
        }
    } else {
        effective_date = rule_date.clone(); // 파일 이름 날짜는 늘 근거로 인정
    }

    // 7) 끊기는가 · 덮는가
    if let Some(marker) = &unit_marker {
        if reasons.is_empty() {
            let units = split_by_plan(blocks, marker, &nested);
            let is_whole = matches!(marker, MarkerFamily::Whole);
            //==============================================================
            // [bong][2026-12-10] '제N조' 가 여러 번 나오는데 whole 을 고르면 다시 물음
            // => 주택자금대출제도(조문 8개)가 한 단위로 뭉쳐 조항 인용을 못 하게 됐던 것
            //==============================================================
            let article_marker = MarkerFamily::Text("article".to_string());
            let article_count = blocks.iter().filter(|block| article_marker.matches(block)).count();
            if is_whole && article_count >= settings.options.min_units {
                reasons.push(format!("'제N조' 가 {}번 나오는데 whole 을 고름 — 조문이 있으면 article", article_count));
            }
            if !is_whole && units.len() < settings.options.min_units {
                reasons.push(format!("{} 로 끊으면 단위가 {}개뿐 (최소 {})", marker.name(), units.len(), settings.options.min_units));
            }
            let coverage = coverage_of(&units, blocks);
            if coverage < settings.options.min_coverage {
                reasons.push(format!(
                    "{} 로 끊은 단위가 본문의 {:.0}% 만 담음 (최소 {:.0}%)",
                    marker.name(),
                    coverage * 100.0,
                    settings.options.min_coverage * 100.0
                ));
            }
        }
    }

    if !reasons.is_empty() {
        return Err(reasons);
    }
    let summary = match answer.get("summary") {
        Some(Value::Bool(flag)) => *flag,
        _ => true,
    };
    let plan = Plan {
        kind,
        title,
        effective_date,
        domain,
        unit: unit_marker.unwrap(),
        chapters: nested,
        summary,
        reason: value_text(answer.get("reason")),
    };
    Ok((plan, warnings))
}

//######################################################################################################
// LLM 부르기
//######################################################################################################

//------------------------------------------------------------------
// 시스템 프롬프트 만들기
//------------------------------------------------------------------
pub fn build_plan_prompt(settings: &PlanSettings) -> String {
    let template = if settings.prompt_text.is_empty() { BUILTIN_PLAN_PROMPT.to_string() } else { settings.prompt_text.clone() };
    let mut kind_lines: Vec<String> = Vec::new();
    for (name, spec) in &settings.kinds.kinds.0 {
        kind_lines.push(format!("- {} : {} (흔한 단위 표시: {})", name, spec.label, spec.markers.join(", ")));
    }
    let (domain_block, domain_key) = match settings.domains {
        Some(domains) => (
            format!("\n[주제 — domain 은 아래 이름 중 하나]\n{}\n", domains.prompt_lines()),
            "\"domain\": \"\", ".to_string(),
        ),
        None => (String::new(), String::new()),
    };
    template
        .trim_end_matches('\n')
        .replace("{kinds}", &kind_lines.join("\n"))
        .replace("{domains}", &domain_block)
        .replace("{domain_key}", &domain_key)
}

//------------------------------------------------------------------
// 계획 캐시 경로 ('<캐시>/plan/<sha>__<프롬프트판>__<프롬프트 지문>__<모델 지문>.json')
// [bong][2026-12-10] 프롬프트 지문 추가 — 종류 표(kinds) · 주제 목록(domains) · 프롬프트 글이 바뀌면
//   옛 답을 꺼내지 않고 다시 묻게 함 (전에는 목록을 고쳐도 옛 답이 그대로 나왔음)
// -in : system_prompt = 실제로 보낼 시스템 프롬프트 (종류 · 주제 목록이 들어 있음)
//------------------------------------------------------------------
fn plan_cache_path(cache_dir: &Path, sha256: &str, prompt_version: &str, system_prompt: &str, model: &str) -> std::path::PathBuf {
    let prompt_print = &sha256_hex(system_prompt.as_bytes())[..8];
    let model_print = &sha256_hex(model.as_bytes())[..8];
    cache_dir.join(format!("{}__{}__{}__{}.json", sha256, prompt_version, prompt_print, model_print))
}

//------------------------------------------------------------------
// 문서 하나 계획 (캐시 → LLM → 검사 → 한 번 다시 → 실패면 None)
// -in : backend = LLM, source · parse_result · card = 문서, settings = 계획 설정
// -in : cache_dir = '<캐시>/plan', force = 캐시 무시
//------------------------------------------------------------------
#[allow(clippy::too_many_arguments)]
pub fn plan_document(
    backend: &mut dyn LlmBackend,
    source: &SourceFile,
    parse_result: &Map<String, Value>,
    card: &Value,
    settings: &PlanSettings,
    cache_dir: &Path,
    force: bool,
) -> PlanOutcome {
    let mut outcome = PlanOutcome::default();
    let blocks = blocks_of(parse_result);
    let system_prompt = build_plan_prompt(settings);
    let cache_path = plan_cache_path(cache_dir, &source.sha256, &settings.prompt_version, &system_prompt, &backend.model_name());

    // 1) 캐시 (검사를 통과했던 답만 남아 있음 — 그래도 다시 검사)
    if cache_path.is_file() && !force {
        if let Ok(text) = read_text(&cache_path) {
            if let Ok(Value::Object(answer)) = serde_json::from_str::<Value>(&text) {
                if let Ok((plan, warnings)) = check_answer(&answer, &blocks, card, &source.file_name, settings) {
                    outcome.plan = Some(plan);
                    outcome.warnings = warnings;
                    outcome.from_cache = true;
                    return outcome;
                }
            }
        }
    }

    // 2) 묻기 (+ 한 번 다시)
    let card_text = serde_json::to_string_pretty(card).unwrap_or_default();
    let mut messages: Vec<Value> = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": format!("[문서 요약표]\n{}\n\n위 문서의 계획을 JSON 하나로만 답하라.", card_text)}),
    ];
    for attempt in 0..2 {
        outcome.calls += 1;
        let content = match backend.chat(&Value::Array(messages.clone()), None) {
            Ok(content) => content,
            Err(error) => {
                outcome.reasons = vec![format!("LLM 오류: {}", error)];
                return outcome;
            }
        };
        let reasons: Vec<String> = match crate::concepts::parse_json_content(&content) {
            Err(parse_error) => vec![format!("JSON 문법 오류({})", parse_error)],
            Ok(answer) => match check_answer(&answer, &blocks, card, &source.file_name, settings) {
                Ok((plan, warnings)) => {
                    let _ = write_text(&cache_path, &serde_json::to_string_pretty(&Value::Object(answer)).unwrap_or_default());
                    outcome.plan = Some(plan);
                    outcome.warnings = warnings;
                    if attempt > 0 {
                        outcome.warnings.push("계획을 한 번 다시 물어 통과".to_string());
                    }
                    return outcome;
                }
                Err(reasons) => reasons,
            },
        };
        outcome.reasons = reasons.clone();
        messages.push(json!({"role": "assistant", "content": content}));
        messages.push(json!({"role": "user", "content": format!(
            "검사를 통과하지 못했다:\n- {}\n요약표를 다시 보고 고친 계획을 JSON 하나로만 답하라.", reasons.join("\n- "))}));
    }
    outcome
}

//------------------------------------------------------------------
// 잠금 항목 → 계획 (잠긴 표시 그대로)
//------------------------------------------------------------------
pub fn plan_from_lock(entry: &crate::lock::LockEntry) -> Result<Plan, String> {
    let unit = MarkerFamily::parse(&entry.unit)?;
    let mut chapters: Vec<MarkerFamily> = Vec::new();
    for name in &entry.chapters {
        chapters.push(MarkerFamily::parse(name)?);
    }
    Ok(Plan {
        kind: entry.kind.clone(),
        title: entry.title.clone(),
        effective_date: entry.effective_date.clone(),
        domain: entry.domain.clone(),
        unit,
        chapters,
        summary: entry.summary,
        reason: String::new(),
    })
}

//------------------------------------------------------------------
// 규칙으로 만든 문서 → 계획 꼴 (잠금 파일에 같이 적으려고)
//------------------------------------------------------------------
pub fn plan_from_document(document: &DocumentStructure) -> Plan {
    let unit = MarkerFamily::parse(&document.unit_marker).unwrap_or(MarkerFamily::Text("article".to_string()));
    let has_chapter_headings = document.units.iter().any(|unit| CHAPTER_HEADING.is_match(&unit.chapter));
    let chapters = if has_chapter_headings { vec![MarkerFamily::Text("chapter".to_string())] } else { Vec::new() };
    Plan {
        kind: document.kind.clone(),
        title: document.name.clone(),
        effective_date: document.effective_date.clone(),
        domain: document.domain.clone(),
        unit,
        chapters,
        summary: !document.spec.summary.is_empty(),
        reason: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert!(date_appears("2012-01-01", "03.경조사지원규정_12.01.01.doc", ""));
        assert!(date_appears("2023-08-28", "감사규정.pdf", "부칙 이 규정은 2023. 8. 28. 부터 시행"));
        assert!(date_appears("2019-07-16", "x.pdf", "2019년 7월 16일 시행"));
        assert!(!date_appears("2019-07-16", "x.pdf", "2019년 7월 1일"));
    }
}
