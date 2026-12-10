//----------------------------------------------------------------------
// ⑤ 구조 만들기 (설계서 4.5) — sdp 블록을 끊어 문서 · 단위(조항 · 절 · 사례) · 장 개념 파일 내용을 짠다
// - 단위 본문은 원문 블록을 마크다운으로 그대로 옮긴다 (LLM 이 다시 쓰지 않음)
// - 규칙 판정기(plan.mode=rule)는 okf_gen/structure.py 를 글자 하나까지 같게 옮긴 것이다 (golden 비교)
// - 계획(plan)이 있으면 plan.rs 의 표시대로 끊은 단위를 받아 같은 꼴로 개념을 짠다
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let units = split_into_units(&blocks, true);                     // 규칙 나누기
// let concepts = render_structure_concepts(&document, &context);   // 개념 파일 내용들
//--------------------------------------------------------------------------------

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

use crate::kinds::KindSpec;
use crate::options::HostOptions;
use crate::sources::{make_iso_date, SourceFile};
use crate::text::{char_len, collapse_spaces, make_slug, nfc, py_split, py_strip, skip_chars, take_chars};

//----------------------------------------------------------------------
// 전역 상수 (okf_gen/structure.py 와 같은 값)
//----------------------------------------------------------------------
pub static ARTICLE_HEADING: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*제\s*(\d+)\s*조(?:\s*의\s*(\d+))?").unwrap()); // 제5조 · 제2조의2
pub static ARTICLE_TITLE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\s*제\s*\d+\s*조(?:\s*의\s*\d+)?\s*[(（]\s*(.+?)\s*[)）]\s*(.*)$").unwrap()); // 제5조(감사인의 자격)
pub static CHAPTER_HEADING: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*제\s*\d+\s*(장|절|편|관)(\s|$)").unwrap()); // 제1장 총칙
static CHAPTER_PARTS: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*제\s*(\d+)\s*(장|절|편|관)\s*(.*)$").unwrap());
pub static NUMBERED_TITLE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*(\d+(?:\.\d+)*)\.?\s+(.+)$").unwrap()); // 1. 적용대상
pub static KOREAN_ORDER_TITLE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*([가-하])\.\s*(.+)$").unwrap()); // 가. 신청
static KOREAN_DATE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(\d{4})\s*년\s*(\d{1,2})\s*월\s*(\d{1,2})\s*일").unwrap());
static DOT_DATE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(\d{4})\.\s*(\d{1,2})\.\s*(\d{1,2})").unwrap());
static ADDENDUM_SPACED: Lazy<Regex> = Lazy::new(|| Regex::new(r"^부\s+칙").unwrap()); // '부 칙<…>'
pub static CASE_QUESTION: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*Q\s*(\d+)\s*[.:)]?\s*(.*)$").unwrap()); // 'Q77 …'
pub static CASE_HEADER: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*사례\s*(\d+)\s*(.*)$").unwrap()); // '사례 107 …'
pub static ROMAN_CHAPTER: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*([ⅠⅡⅢⅣⅤⅥⅦⅧⅨⅩ]|⊙|◎|부록)").unwrap()); // 'Ⅲ. …'
pub static CASE_QUESTION_TAIL: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(.{0,30}?)\s*Q\s*(\d+)\s*$").unwrap()); // '관인지? Q1'
pub static CASE_SUBCHAPTER: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*주요\s*상담사례\s*(\d+\.\s*.+)$").unwrap());
pub static TOC_LEADER: Lazy<Regex> = Lazy::new(|| Regex::new(r"(…{2,}|·{3,}|\.{4,})\s*\d+\s*$").unwrap()); // 목차 점선 + 쪽
static TABLE_BAR: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s*\|\s*").unwrap()); // 표 칸 구분자

const UNIT_LEVEL_SHARE: f64 = 0.25; // 단위 후보 수준 = 가장 많은 수준 개수의 25% 이상
const MIN_PROMOTED_ARTICLES: usize = 3; // '제N조(제목)' 문단이 이만큼 있어야 조항 제목으로 올림
pub const MIN_PREAMBLE_CHARS: usize = 30; // 첫 단위 앞 글이 이보다 짧으면 '머리말' 을 만들지 않음
const DESCRIPTION_SNIPPET_CHARS: usize = 80; // description 에 붙이는 본문 앞부분 글자 수
pub const PREAMBLE_TITLE: &str = "머리말";
pub const WHOLE_TITLE: &str = "본문";
const MIN_CASES: usize = 10; // 사례 표시가 이만큼 있어야 사례집으로 봄
const CASE_TITLE_CHARS: usize = 60; // 사례 절 이름(질문) 최대 글자 수
const CASE_HEADER_MAX_CHARS: usize = 80; // '사례 N 제목' 문단은 이보다 짧아야 사례 시작
const BARE_CASE_MAX_CHARS: usize = 20; // 번호만 있는 사례 절의 글 길이 상한
const CHAPTER_LINE_SNIPPET_CHARS: usize = 70; // 장 목록 줄에 붙이는 본문 첫머리 글자 수
const CASE_MARK_MAX_CHARS: usize = 3; // 'A' · '신고' 처럼 질문 앞에 끼어든 짧은 표시 문단 길이
const CHAPTER_SLUG_CHARS: usize = 60; // 장 파일 이름 최대 글자 수

pub type Block = Map<String, Value>;

//######################################################################################################
// 블록 도우미
//######################################################################################################

//------------------------------------------------------------------
// 블록 종류 ('paragraph' · 'heading' · 'table' · 'list_item' · 'header' …)
//------------------------------------------------------------------
pub fn block_type(block: &Block) -> &str {
    match block.get("type") {
        Some(Value::String(text)) => text.as_str(),
        _ => "",
    }
}

//------------------------------------------------------------------
// 블록 글 정리 => NFC + 앞뒤 공백 지우기 (들여쓰기 4칸은 마크다운에서 코드 블록이 되므로 반드시 지움)
//------------------------------------------------------------------
pub fn clean_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => py_strip(&nfc(text)).to_string(),
        _ => String::new(),
    }
}

pub fn block_text(block: &Block) -> String {
    clean_text(block.get("text"))
}

//------------------------------------------------------------------
// 제목 수준 (Python: block.get("level") or 1)
//------------------------------------------------------------------
pub fn block_level(block: &Block) -> i64 {
    match block.get("level") {
        Some(Value::Number(number)) => {
            let level = number.as_i64().unwrap_or(0);
            if level == 0 {
                1
            } else {
                level
            }
        }
        _ => 1,
    }
}

//------------------------------------------------------------------
// 쪽 번호 (정수일 때만)
//------------------------------------------------------------------
pub fn block_page(block: &Block) -> Option<i64> {
    match block.get("page") {
        Some(Value::Number(number)) => number.as_i64(),
        _ => None,
    }
}

//------------------------------------------------------------------
// 새 블록 하나 만들기 (승격 · 질문 되살리기용)
//------------------------------------------------------------------
fn make_block(block_type_name: &str, level: Option<i64>, text: &str, page: Option<&Value>) -> Block {
    let mut block = Map::new();
    block.insert("type".to_string(), Value::String(block_type_name.to_string()));
    if let Some(level) = level {
        block.insert("level".to_string(), json!(level));
    }
    block.insert("text".to_string(), Value::String(text.to_string()));
    block.insert("page".to_string(), page.cloned().unwrap_or(Value::Null));
    block
}

//######################################################################################################
// 단위 (조항 · 절 · 사례)
//######################################################################################################
#[derive(Debug, Clone, Default)]
pub struct Unit {
    pub number: String,     // 표시 번호 ('제5조' · '1' · 'Q77' · '')
    pub title: String,      // 단위 제목 (파일 이름의 재료)
    pub chapter: String,    // 장 경로 ('Ⅲ … > 2. … > 나. …')
    pub blocks: Vec<Block>, // 원문 블록
    pub heading: String,    // 단위를 시작한 제목 글
    pub pages: Vec<i64>,    // [첫 쪽, 끝 쪽] (없으면 빈 목록)
    pub body_md: String,    // 본문 마크다운
    pub text: String,       // 글만 이은 것
    pub slug: String,       // 파일 이름
}

impl Unit {
    pub fn new(number: &str, title: &str, chapter: &str, heading: &str) -> Unit {
        Unit {
            number: number.to_string(),
            title: title.to_string(),
            chapter: chapter.to_string(),
            heading: heading.to_string(),
            ..Default::default()
        }
    }

    //------------------------------------------------------------------
    // 표시 이름 ('제5조 감사인의 자격' · 번호 없으면 제목만)
    //------------------------------------------------------------------
    pub fn label(&self) -> String {
        if self.number.is_empty() {
            return self.title.clone();
        }
        py_strip(&format!("{} {}", self.number, self.title)).to_string()
    }
}

//------------------------------------------------------------------
// 글자 사이가 띄어진 제목 붙이기 ('부     칙' → '부칙'), 아니면 공백 덩어리를 하나로
//------------------------------------------------------------------
pub fn join_spaced_letters(text: &str) -> String {
    let parts = py_split(text);
    if parts.len() >= 2 {
        let all_single = parts.iter().all(|part| char_len(part) == 1);
        if all_single {
            return parts.concat();
        }
    }
    collapse_spaces(text)
}

//------------------------------------------------------------------
// 장 · 절 제목 정리 ('제 3장 감사계획과 실시' → '제3장 감사계획과 실시', '제1장 총 칙' → '제1장 총칙')
//------------------------------------------------------------------
pub fn normalize_chapter(text: &str) -> String {
    let cleaned = py_strip(&nfc(text)).to_string();
    match CHAPTER_PARTS.captures(&cleaned) {
        None => join_spaced_letters(&cleaned),
        Some(captures) => {
            let rest_raw = captures.get(3).map(|item| item.as_str()).unwrap_or("");
            let rest = if rest_raw.is_empty() { String::new() } else { join_spaced_letters(rest_raw) };
            let joined = format!("제{}{} {}", &captures[1], &captures[2], rest);
            py_strip(&joined).to_string()
        }
    }
}

//------------------------------------------------------------------
// 조항 제목 글을 번호 · 제목으로 나누기
// -in : heading_text = '제5조(감사인의 자격)' | '1. 적용대상' | '부     칙'
// -out: (number, title) = ('제5조', '감사인의 자격') | ('1', '적용대상') | ('', '부칙')
//------------------------------------------------------------------
pub fn split_heading(heading_text: &str) -> (String, String) {
    let cleaned = py_strip(&nfc(heading_text)).to_string();
    let text = ADDENDUM_SPACED.replace(&cleaned, "부칙").to_string();

    //-------------------------------------------------------------------
    if let Some(article) = ARTICLE_HEADING.captures(&text) {
        // 제N조(의M)
        let mut number = format!("제{}조", &article[1]);
        if let Some(sub) = article.get(2) {
            number.push_str(&format!("의{}", sub.as_str()));
        }
        let mut title = match ARTICLE_TITLE.captures(&text) {
            Some(title_captures) => title_captures[1].to_string(),
            None => py_strip(&text[article.get(0).unwrap().end()..]).to_string(), // 괄호 없는 꼴
        };
        if title.is_empty() {
            title = number.clone();
        }
        return (number, join_spaced_letters(&title));
    }
    //-------------------------------------------------------------------
    if let Some(numbered) = NUMBERED_TITLE.captures(&text) {
        return (numbered[1].to_string(), join_spaced_letters(&numbered[2]));
    }
    //-------------------------------------------------------------------
    if let Some(korean) = KOREAN_ORDER_TITLE.captures(&text) {
        return (korean[1].to_string(), join_spaced_letters(&korean[2]));
    }
    //-------------------------------------------------------------------
    (String::new(), join_spaced_letters(&text)) // 번호 없는 제목 (부칙 · 별지 …)
}

//------------------------------------------------------------------
// Python Counter.most_common(1) — 같은 개수면 먼저 나온 값
//------------------------------------------------------------------
fn most_common(values: &[i64]) -> i64 {
    let mut order: Vec<i64> = Vec::new();
    let mut counts: BTreeMap<i64, usize> = BTreeMap::new();
    for value in values {
        if !counts.contains_key(value) {
            order.push(*value);
        }
        *counts.entry(*value).or_insert(0) += 1;
    }
    let mut best = order[0];
    let mut best_count = 0;
    for value in order {
        let count = counts[&value];
        if count > best_count {
            best = value;
            best_count = count;
        }
    }
    best
}

//------------------------------------------------------------------
// 단위 제목 수준 정하기
// => 제N조 제목이 있으면 그 수준(가장 흔한 값), 없으면 충분히 자주 나오는 가장 얕은 수준
// -out: (unit_level:Option<i64>, has_articles:bool)
//------------------------------------------------------------------
pub fn decide_unit_level(headings: &[&Block]) -> (Option<i64>, bool) {
    if headings.is_empty() {
        return (None, false);
    }
    let mut article_levels: Vec<i64> = Vec::new();
    let mut all_levels: Vec<i64> = Vec::new();
    for heading in headings {
        let level = block_level(heading);
        all_levels.push(level);
        if ARTICLE_HEADING.is_match(&block_text(heading)) {
            article_levels.push(level);
        }
    }
    if !article_levels.is_empty() {
        return (Some(most_common(&article_levels)), true);
    }

    // 제N조가 없으면 : 충분히 자주 나오는 가장 얕은 수준 (장 · 절 제목은 세지 않음)
    let mut level_order: Vec<i64> = Vec::new();
    let mut level_counts: BTreeMap<i64, usize> = BTreeMap::new();
    for heading in headings {
        if CHAPTER_HEADING.is_match(&block_text(heading)) {
            continue;
        }
        let level = block_level(heading);
        if !level_counts.contains_key(&level) {
            level_order.push(level);
        }
        *level_counts.entry(level).or_insert(0) += 1;
    }
    let largest_count = level_counts.values().copied().max().unwrap_or(0);
    let min_count = f64::max(2.0, largest_count as f64 * UNIT_LEVEL_SHARE);
    let mut repeated_levels: Vec<i64> = Vec::new();
    for level in &level_order {
        if level_counts[level] as f64 >= min_count {
            repeated_levels.push(*level);
        }
    }
    if !repeated_levels.is_empty() {
        return (Some(*repeated_levels.iter().min().unwrap()), false);
    }
    (Some(most_common(&all_levels)), false)
}

//------------------------------------------------------------------
// 표 블록을 GFM 표로 => 머리 줄 아래 구분 줄만 넣는다
//------------------------------------------------------------------
pub fn render_table(block: &Block) -> String {
    let raw = match block.get("text") {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    };
    let mut lines: Vec<String> = Vec::new();
    for line in raw.split('\n') {
        let stripped = py_strip(line);
        if !stripped.is_empty() {
            lines.push(stripped.to_string());
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    // 열 수 = 가장 많은 칸 수 (rows 가 있으면 그것으로)
    let mut column_count = 0usize;
    if let Some(Value::Array(rows)) = block.get("rows") {
        for row in rows {
            if let Value::Array(cells) = row {
                column_count = column_count.max(cells.len());
            }
        }
    }
    if column_count == 0 {
        let bars = lines[0].matches('|').count() as i64;
        column_count = std::cmp::max(1, bars - 1) as usize;
    }
    let separator = format!("|{}", "---|".repeat(column_count));
    let mut rendered: Vec<String> = vec![lines[0].clone(), separator];
    rendered.extend(lines[1..].iter().cloned());
    rendered.join("\n")
}

//------------------------------------------------------------------
// 블록 목록을 마크다운 본문으로 (단위 안 제목은 '### ')
//------------------------------------------------------------------
pub fn render_blocks(blocks: &[Block]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for block in blocks {
        let text = block_text(block);
        match block_type(block) {
            "table" => {
                let table_text = render_table(block);
                if !table_text.is_empty() {
                    parts.push(table_text);
                }
            }
            "list_item" => {
                if !text.is_empty() {
                    parts.push(format!("- {}", text));
                }
            }
            "heading" => {
                if !text.is_empty() {
                    parts.push(format!("### {}", text));
                }
            }
            _ => {
                if !text.is_empty() {
                    parts.push(text); // 문단 (그 밖의 종류도 문단으로)
                }
            }
        }
    }
    // 목록 항목이 이어지면 한 줄씩, 나머지는 빈 줄로 띄움
    let mut joined = String::new();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            let both_list_items = part.starts_with("- ") && parts[index - 1].starts_with("- ");
            joined.push_str(if both_list_items { "\n" } else { "\n\n" });
        }
        joined.push_str(part);
    }
    joined
}

//------------------------------------------------------------------
// 블록들의 글만 이어 붙이기
//------------------------------------------------------------------
pub fn plain_text_of(blocks: &[Block]) -> String {
    let mut texts: Vec<String> = Vec::new();
    for block in blocks {
        let text = block_text(block);
        if !text.is_empty() {
            texts.push(text);
        }
    }
    texts.join(" ")
}

//------------------------------------------------------------------
// 블록들의 쪽 범위 ([첫 쪽, 끝 쪽], 없으면 빈 목록)
//------------------------------------------------------------------
pub fn page_range_of(blocks: &[Block]) -> Vec<i64> {
    let pages: Vec<i64> = blocks.iter().filter_map(block_page).collect();
    if pages.is_empty() {
        return Vec::new();
    }
    vec![*pages.iter().min().unwrap(), *pages.iter().max().unwrap()]
}

//------------------------------------------------------------------
// 글에서 가장 늦은 날짜 찾기 (부칙의 'YYYY년 M월 D일' · 'YYYY.M.D')
//------------------------------------------------------------------
pub fn latest_date_in(text: &str) -> String {
    let mut found: Vec<String> = Vec::new();
    for pattern in [&*KOREAN_DATE, &*DOT_DATE] {
        for captures in pattern.captures_iter(text) {
            let year: i32 = captures[1].parse().unwrap_or(0);
            let month: u32 = captures[2].parse().unwrap_or(0);
            let day: u32 = captures[3].parse().unwrap_or(0);
            let candidate = make_iso_date(year, month, day);
            if !candidate.is_empty() {
                found.push(candidate);
            }
        }
    }
    found.into_iter().max().unwrap_or_default()
}

//------------------------------------------------------------------
// 문단으로 읽힌 조문을 제목으로 올리기 ('제1조(목적) …' 문단이 3개 이상인 문서)
//------------------------------------------------------------------
pub fn promote_paragraph_articles(blocks: &[Block]) -> Vec<Block> {
    // 1) 올릴 만한지 세기
    let mut candidate_count = 0;
    for block in blocks {
        if block_type(block) == "paragraph" && ARTICLE_TITLE.is_match(&block_text(block)) {
            candidate_count += 1;
        }
    }
    if candidate_count < MIN_PROMOTED_ARTICLES {
        return blocks.to_vec();
    }

    // 2) 바꾸기
    let mut promoted: Vec<Block> = Vec::new();
    for block in blocks {
        let kind = block_type(block);
        let text = block_text(block);
        let is_paragraph = kind == "paragraph";
        let article = if is_paragraph { ARTICLE_TITLE.captures(&text) } else { None };
        let is_chapter_paragraph = is_paragraph && CHAPTER_HEADING.is_match(&text) && char_len(&text) <= 40;

        //-------------------------------------------------------------------
        if let Some(article) = article {
            // 제N조(제목) 본문 → 제목 + 본문
            let title_part = article.get(1).unwrap().as_str();
            let heading_end = text.find(title_part).unwrap_or(0) + title_part.len();
            let closing: Option<(usize, usize)> = match text[heading_end..].find(')') {
                Some(position) => Some((heading_end + position, 1)),
                None => text[heading_end..].find('）').map(|position| (heading_end + position, '）'.len_utf8())),
            };
            let heading_text = match closing {
                Some((position, width)) => text[..position + width].to_string(),
                None => text[..heading_end].to_string(),
            };
            let rest_text = py_strip(&text[heading_text.len()..]).to_string();
            promoted.push(make_block("heading", Some(1), &heading_text, block.get("page")));
            if !rest_text.is_empty() {
                promoted.push(make_block("paragraph", None, &rest_text, block.get("page")));
            }
        }
        //-------------------------------------------------------------------
        else if is_chapter_paragraph {
            promoted.push(make_block("heading", Some(1), &text, block.get("page"))); // 제1장 총칙 → 장 제목
        }
        //-------------------------------------------------------------------
        else if kind == "heading" {
            let mut deeper = block.clone(); // 원래 제목 → 조항 안 소제목
            deeper.insert("level".to_string(), json!(block_level(block) + 1));
            promoted.push(deeper);
        }
        //-------------------------------------------------------------------
        else {
            promoted.push(block.clone());
        }
    }
    promoted
}

//------------------------------------------------------------------
// 블록을 단위로 나누기 (제목 수준 기준 — 규칙 판정기)
// -in : blocks, allow_promotion = 문단 조문을 제목으로 올릴지 (매뉴얼류는 false)
// -out: (units, unit_level, has_articles)
//------------------------------------------------------------------
pub fn split_into_units(blocks: &[Block], allow_promotion: bool) -> (Vec<Unit>, Option<i64>, bool) {
    split_into_units_with(blocks, allow_promotion, None)
}

//------------------------------------------------------------------
// [bong][2026-12-10] 제목 수준을 정해 줄 수 있는 판 (구조 계획의 heading_level:N)
// -option : forced_level = 이 수준의 제목에서 끊음 (None 이면 규칙으로 정함)
//------------------------------------------------------------------
pub fn split_into_units_with(blocks: &[Block], allow_promotion: bool, forced_level: Option<i64>) -> (Vec<Unit>, Option<i64>, bool) {
    // 0) 문단으로 읽힌 조문을 제목으로
    let promoted: Vec<Block> = if allow_promotion { promote_paragraph_articles(blocks) } else { blocks.to_vec() };

    // 1) 쪽 머리글은 뺌
    let body_blocks: Vec<Block> = promoted.into_iter().filter(|block| block_type(block) != "header").collect();
    let headings: Vec<&Block> = body_blocks.iter().filter(|block| block_type(block) == "heading").collect();
    let (mut unit_level, has_articles) = decide_unit_level(&headings);
    if forced_level.is_some() && !headings.is_empty() {
        unit_level = forced_level;
    }

    // 2) 제목이 없으면 문서 전체가 한 절
    let unit_level = match unit_level {
        Some(level) => level,
        None => {
            let mut whole = Unit::new("", WHOLE_TITLE, "", "");
            whole.blocks = body_blocks;
            return (vec![whole], None, false);
        }
    };

    // 3) 위에서 아래로 훑으며 끊는다
    let mut units: Vec<Unit> = Vec::new();
    let mut preamble_blocks: Vec<Block> = Vec::new(); // 첫 단위 앞 블록
    let mut current: Option<usize> = None; // 지금 채우는 단위 (units 안 번호)
    let mut current_chapter = String::new(); // 지금 장 · 절 제목
    let mut seen_first_heading = false;

    for block in body_blocks {
        let is_heading = block_type(&block) == "heading";
        if !is_heading {
            match current {
                None => preamble_blocks.push(block),
                Some(index) => units[index].blocks.push(block),
            }
            continue;
        }

        let level = block_level(&block);
        let text = block_text(&block);
        let is_first_heading = !seen_first_heading;
        seen_first_heading = true;

        //-------------------------------------------------------------------
        if level > unit_level {
            // 단위 안 소제목 → 본문
            match current {
                None => preamble_blocks.push(block),
                Some(index) => units[index].blocks.push(block),
            }
        }
        //-------------------------------------------------------------------
        else if CHAPTER_HEADING.is_match(&text) {
            current_chapter = normalize_chapter(&text); // 장 · 절 · 편 → 다음 단위들의 묶음 이름
        }
        //-------------------------------------------------------------------
        else if level < unit_level && is_first_heading && current.is_none() {
            preamble_blocks.push(block); // 문서 제목
        }
        //-------------------------------------------------------------------
        else {
            // 새 단위 시작
            let is_article = ARTICLE_HEADING.is_match(&text);

            // 본문 없는 비조항 제목('[별지 제9호 서식] …') 바로 뒤 비조항 제목은 그 안의 소제목으로
            if let Some(index) = current {
                let previous = &units[index];
                let previous_is_empty_extra = previous.blocks.is_empty()
                    && !ARTICLE_HEADING.is_match(&previous.heading)
                    && !previous.heading.is_empty();
                if previous_is_empty_extra && !is_article {
                    units[index].blocks.push(block);
                    continue;
                }
            }

            // 조항 문서에서 제N조가 아닌 제목(부칙 · 별지)이 나오면 장 묶음이 끝난 것
            if has_articles && !is_article {
                current_chapter = String::new();
            }
            let (number, title) = split_heading(&text);
            units.push(Unit::new(&number, &title, &current_chapter, &text));
            current = Some(units.len() - 1);
        }
    }

    // 4) 머리말 — 첫 단위 앞 글이 충분히 길면 단위 하나로
    let preamble_text = plain_text_of(&preamble_blocks);
    if char_len(&preamble_text) >= MIN_PREAMBLE_CHARS {
        let mut preamble = Unit::new("", PREAMBLE_TITLE, "", "");
        preamble.blocks = preamble_blocks;
        units.insert(0, preamble);
    } else if units.is_empty() {
        let mut whole = Unit::new("", WHOLE_TITLE, "", "");
        whole.blocks = preamble_blocks;
        units.push(whole);
    }
    (units, Some(unit_level), has_articles)
}

//------------------------------------------------------------------
// 블록 하나가 사례 시작인지 보기
// -out: (number, title, label) — label = 'Q' | 'Q-tail' | '사례' (사례 아니면 빈 글)
//------------------------------------------------------------------
pub fn case_marker_of(block: &Block) -> (String, String, String) {
    let kind = block_type(block);
    let text = block_text(block);
    if kind != "paragraph" && kind != "header" {
        return (String::new(), String::new(), String::new());
    }
    //-------------------------------------------------------------------
    if kind == "paragraph" {
        if let Some(question) = CASE_QUESTION.captures(&text) {
            return (question[1].to_string(), py_strip(&question[2]).to_string(), "Q".to_string());
        }
    }
    //-------------------------------------------------------------------
    if kind == "paragraph" {
        if let Some(tail) = CASE_QUESTION_TAIL.captures(&text) {
            return (tail[2].to_string(), py_strip(&tail[1]).to_string(), "Q-tail".to_string());
        }
    }
    //-------------------------------------------------------------------
    if let Some(header) = CASE_HEADER.captures(&text) {
        if char_len(&text) <= CASE_HEADER_MAX_CHARS {
            return (header[1].to_string(), py_strip(&header[2]).to_string(), "사례".to_string());
        }
    }
    (String::new(), String::new(), String::new())
}

//------------------------------------------------------------------
// 목차 줄인지 ('Q75. 회사 로고가 … ……… 44')
//------------------------------------------------------------------
pub fn looks_like_toc_line(text: &str) -> bool {
    TOC_LEADER.is_match(&py_strip(text))
}

//------------------------------------------------------------------
// 사례집 장 경로 글
//------------------------------------------------------------------
fn case_chapter_text(current_chapter: &str, current_subchapter: &str, heading_path: &[(i64, String)]) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !current_chapter.is_empty() {
        parts.push(current_chapter.to_string());
    }
    if !current_subchapter.is_empty() {
        parts.push(current_subchapter.to_string());
    }
    for (_, heading_title) in heading_path {
        parts.push(heading_title.clone());
    }
    parts.join(" > ")
}

//------------------------------------------------------------------
// 사례집이면 사례 하나를 절 하나로 나누기 (사례 표시가 MIN_CASES 보다 적으면 None)
//------------------------------------------------------------------
pub fn split_into_case_units(blocks: &[Block]) -> Option<Vec<Unit>> {
    // 1) 사례집인지 세기 (같은 번호가 쪽마다 되풀이되므로 번호 종류로)
    let mut case_numbers: Vec<String> = Vec::new();
    for block in blocks {
        let (number, _, _) = case_marker_of(block);
        if !number.is_empty() && !case_numbers.contains(&number) {
            case_numbers.push(number);
        }
    }
    if case_numbers.len() < MIN_CASES {
        return None;
    }

    // 2) 위에서 아래로 훑으며 끊기
    let mut units: Vec<Unit> = Vec::new();
    let mut preamble_blocks: Vec<Block> = Vec::new();
    let mut current: Option<usize> = None;
    let mut current_chapter = String::new(); // 큰 장 (Ⅰ · Ⅱ · Ⅲ …)
    let mut current_case = String::new(); // 지금 사례 번호
    let mut current_subchapter = String::new(); // 작은 장
    let mut pending_tail = String::new(); // 'Q-tail' 질문 끝 조각
    let mut waiting_question = false; // 질문이 다음 문단에 있음
    let mut seen_cases: Vec<String> = Vec::new(); // 이미 나온 사례 번호
    let mut chapter_level: i64 = 0; // 큰 장 제목 수준
    let mut heading_path: Vec<(i64, String)> = Vec::new(); // 큰 장보다 깊은 제목들
    let mut uses_heading_path = true;
    for block in blocks {
        if block_type(block) == "paragraph" && CASE_SUBCHAPTER.is_match(&block_text(block)) {
            uses_heading_path = false; // '주요 상담사례 N.' 표시가 있는 문서는 소제목 경로를 쓰지 않음
            break;
        }
    }

    for block in blocks {
        let kind = block_type(block);
        let text = block_text(block);
        let (number, case_title, label) = case_marker_of(block);

        //-------------------------------------------------------------------
        if looks_like_toc_line(&text) {
            continue; // 목차 줄은 버림
        }
        //-------------------------------------------------------------------
        else if !number.is_empty() {
            // 사례 시작
            if number == current_case && current.is_some() {
                if kind != "header" {
                    units[current.unwrap()].blocks.push(block.clone()); // 같은 번호의 문단은 본문
                }
                continue; // 쪽 머리글 되풀이는 버림
            }
            if seen_cases.contains(&number) {
                continue; // 색인표 · 목차
            }
            seen_cases.push(number.clone());

            // 번호 표시만 이어지는 쪽 → 한 절('Q20·Q21·Q22')로 묶음
            let previous_is_bare = match current {
                Some(index) => {
                    waiting_question
                        && pending_tail.is_empty()
                        && units[index].number.starts_with('Q')
                        && char_len(&plain_text_of(&units[index].blocks)) <= BARE_CASE_MAX_CHARS
                }
                None => false,
            };
            if label == "Q" && case_title.is_empty() && previous_is_bare {
                let index = current.unwrap();
                units[index].number = format!("{}·Q{}", units[index].number, number);
                units[index].title = units[index].number.clone();
                units[index].blocks.push(block.clone());
                current_case = number;
                continue;
            }
            current_case = number.clone();
            let title = if case_title.is_empty() { format!("{} {}", label, number) } else { take_chars(&case_title, CASE_TITLE_CHARS) };
            let chapter = case_chapter_text(&current_chapter, &current_subchapter, &heading_path);
            let number_label = if label == "Q-tail" { "Q" } else { label.as_str() };
            let mut unit = Unit::new(&format!("{}{}", number_label, number), &title, &chapter, &text);
            if label == "Q-tail" {
                pending_tail = case_title.clone(); // 질문은 다음 문단을 받아 완성
                waiting_question = true;
            } else if label == "Q" {
                unit.blocks.push(block.clone()); // 질문 문단은 본문 첫 줄로
                waiting_question = case_title.is_empty();
            }
            units.push(unit);
            current = Some(units.len() - 1);
        }
        //-------------------------------------------------------------------
        else if kind == "header" {
            continue; // 그 밖의 쪽 머리글 · 바닥글은 버림
        }
        //-------------------------------------------------------------------
        else if kind == "paragraph" && CASE_SUBCHAPTER.is_match(&text) {
            let captures = CASE_SUBCHAPTER.captures(&text).unwrap();
            current_subchapter = py_strip(&captures[1]).to_string(); // '주요 상담사례 1. …' → 작은 장
        }
        //-------------------------------------------------------------------
        else if waiting_question && kind == "paragraph" && char_len(&text) <= CASE_MARK_MAX_CHARS {
            units[current.unwrap()].blocks.push(block.clone()); // 'A' · '신고' 같은 표시
        }
        //-------------------------------------------------------------------
        else if waiting_question && kind == "paragraph" {
            // 번호 다음 문단 = 질문
            let index = current.unwrap();
            let question = format!("{}{}", text, pending_tail);
            units[index].title = take_chars(&question, CASE_TITLE_CHARS);
            if !pending_tail.is_empty() {
                let revived = format!("{} {}", units[index].number, question);
                units[index].blocks.push(make_block("paragraph", None, &revived, block.get("page")));
            } else {
                units[index].blocks.push(block.clone());
            }
            pending_tail = String::new();
            waiting_question = false;
        }
        //-------------------------------------------------------------------
        else if kind == "heading" {
            // 사례가 아닌 제목 → 설명 절
            let level = block_level(block);
            let is_deeper = uses_heading_path && chapter_level > 0 && level > chapter_level;
            let is_roman = ROMAN_CHAPTER.is_match(&text);
            let is_chapter = CHAPTER_HEADING.is_match(&text);
            if is_roman {
                current_chapter = text.clone(); // 큰 장 → 경로 새로
                current_subchapter = String::new();
                chapter_level = level;
                heading_path.clear();
            } else if is_chapter {
                current_subchapter = normalize_chapter(&text); // 책 뒤 법 조문의 '제1장 총칙' → 작은 장
                heading_path.clear();
            } else if is_deeper {
                while let Some(last) = heading_path.last() {
                    if last.0 >= level {
                        heading_path.pop(); // 같은 · 깊은 수준은 걷어냄
                    } else {
                        break;
                    }
                }
            }
            current_case = String::new();
            waiting_question = false;
            pending_tail = String::new();
            let chapter = case_chapter_text(&current_chapter, &current_subchapter, &heading_path);
            units.push(Unit::new("", &text, &chapter, &text));
            current = Some(units.len() - 1);
            if is_deeper && !is_roman && !is_chapter {
                heading_path.push((level, text.clone()));
            }
        }
        //-------------------------------------------------------------------
        else {
            match current {
                None => preamble_blocks.push(block.clone()),
                Some(index) => units[index].blocks.push(block.clone()),
            }
        }
    }

    // 3) 본문 없는 제목 절은 버림
    let mut kept_units: Vec<Unit> = Vec::new();
    for unit in units {
        if !py_strip(&plain_text_of(&unit.blocks)).is_empty() {
            kept_units.push(unit);
        }
    }

    // 4) 머리말
    if char_len(&plain_text_of(&preamble_blocks)) >= MIN_PREAMBLE_CHARS {
        let mut preamble = Unit::new("", PREAMBLE_TITLE, "", "");
        preamble.blocks = preamble_blocks;
        kept_units.insert(0, preamble);
    }
    Some(kept_units)
}

//------------------------------------------------------------------
// 단위 파일 이름 정하기 (번호가 아니라 제목, 겹치면 -2 · -3)
//------------------------------------------------------------------
pub fn assign_unit_slugs(units: &mut [Unit]) {
    let mut used: BTreeMap<String, usize> = BTreeMap::new();
    for unit in units.iter_mut() {
        let base_slug = make_slug(&unit.title);
        let count = used.get(&base_slug).copied().unwrap_or(0) + 1;
        used.insert(base_slug.clone(), count);
        unit.slug = if count == 1 { base_slug } else { format!("{}-{}", base_slug, count) };
    }
}

//------------------------------------------------------------------
// 단위들의 본문 · 글 · 쪽 채우기 + 파일 이름
//------------------------------------------------------------------
pub fn finish_units(units: &mut Vec<Unit>) {
    for unit in units.iter_mut() {
        unit.pages = page_range_of(&unit.blocks);
        unit.body_md = render_blocks(&unit.blocks);
        unit.text = plain_text_of(&unit.blocks);
    }
    assign_unit_slugs(units);
}

//######################################################################################################
// 문서 하나의 구조
//######################################################################################################
#[derive(Debug, Clone)]
pub struct DocumentStructure {
    pub source: SourceFile,      // 원본 파일
    pub name: String,            // 판과 무관한 이름
    pub effective_date: String,  // 시행일 ('' = 모름)
    pub kind: String,            // 종류 표의 이름 ('regulation' · 'casebook' …)
    pub spec: KindSpec,          // 종류 정보 (폴더 · type)
    pub domain: String,          // 주제 ('' = 판정 안 함)
    pub units: Vec<Unit>,        // 단위들
    pub parse_title: String,     // sdp 제목
    pub parse_format: String,    // 원본 형식
    pub page_count: Option<i64>, // 쪽 수
    pub parser_version: String,  // sdp 판
    pub doc_slug: String,        // 문서 파일 이름
    pub reference_slug: String,  // 원본(Reference) 파일 이름
    pub warnings: Vec<String>,   // 사람이 볼 경고
    pub plan_source: String,     // 'rule' | 'llm' | 'lock' | 'override'
    pub unit_marker: String,     // 단위 표시 (결과 보고용)
}

impl DocumentStructure {
    pub fn folder(&self) -> String {
        self.spec.folder.clone()
    }
    pub fn doc_rel_path(&self) -> String {
        format!("{}/{}.md", self.spec.folder, self.doc_slug)
    }
    pub fn units_folder(&self) -> String {
        format!("{}/{}", self.spec.folder, self.doc_slug)
    }
    pub fn unit_rel_path(&self, unit: &Unit) -> String {
        format!("{}/{}.md", self.units_folder(), unit.slug)
    }
    pub fn display_name(&self) -> String {
        if self.effective_date.is_empty() {
            return self.name.clone();
        }
        format!("{}({})", self.name, self.effective_date)
    }
}

//------------------------------------------------------------------
// 구조 만들기에 필요한 설정 묶음
//------------------------------------------------------------------
pub struct RenderContext<'a> {
    pub host: &'a HostOptions,       // 확장 키 앞머리 · 원본 위치 글
    pub chapter_folder: String,      // '장'
    pub chapter_min_units: usize,    // 장별 목록을 만들 절 수 (40)
    pub sources_folder: String,      // 'sources'
}

//------------------------------------------------------------------
// 장별 목록을 쓸지 => 종류가 허락하고, 절이 많고, 절 절반 넘게 장 이름이 있을 때
//------------------------------------------------------------------
pub fn uses_chapter_index(document: &DocumentStructure, context: &RenderContext) -> bool {
    if !document.spec.chapter_index {
        return false;
    }
    if document.units.len() <= context.chapter_min_units {
        return false;
    }
    let with_chapter = document.units.iter().filter(|unit| !unit.chapter.is_empty()).count();
    with_chapter * 2 > document.units.len()
}

//------------------------------------------------------------------
// 표 칸 구분자 · 공백을 정리한 한 줄 글
//------------------------------------------------------------------
fn one_line(text: &str) -> String {
    let without_bars = TABLE_BAR.replace_all(text, " ").to_string();
    py_strip(&collapse_spaces(&without_bars)).to_string()
}

//------------------------------------------------------------------
// 절 한 줄 (장 목록 · 매뉴얼 목록) => 제목만으로 모를 때 본문 첫머리를 붙임
//------------------------------------------------------------------
pub fn unit_list_line(document: &DocumentStructure, unit: &Unit) -> String {
    let label = unit.label();
    let mut snippet = one_line(&unit.text);
    if snippet.starts_with(&unit.number) {
        snippet = py_strip(&skip_chars(&snippet, char_len(&unit.number))).to_string();
    }
    if snippet.starts_with(&unit.title) {
        snippet = py_strip(&skip_chars(&snippet, char_len(&unit.title))).to_string();
    }
    snippet = py_strip(&take_chars(&snippet, CHAPTER_LINE_SNIPPET_CHARS)).to_string();
    let mut line = format!("* [{}](</{}>)", label, document.unit_rel_path(unit));
    if !snippet.is_empty() {
        line.push_str(&format!(" - {}", snippet));
    }
    line
}

//------------------------------------------------------------------
// 개념 파일 내용 하나
//------------------------------------------------------------------
#[derive(Debug, Clone)]
pub struct ConceptDraft {
    pub rel_path: String,         // 번들 안 경로
    pub meta: Map<String, Value>, // 앞머리 (내부 이름, generated · verified 없음)
    pub body: String,             // 본문
}

//------------------------------------------------------------------
// 장별 목록(Chapter) 개념 만들기 => 문서 → 장 나무 → 절
// -out: (top_lines = 문서 본문에 넣을 줄, chapter_concepts)
//------------------------------------------------------------------
pub fn build_chapter_concepts(
    document: &DocumentStructure,
    source_entry: &Map<String, Value>,
    src_info: &Map<String, Value>,
    context: &RenderContext,
) -> (Vec<String>, Vec<ConceptDraft>) {
    let host = context.host;
    let footnote_id = source_entry.get("id").and_then(|value| value.as_str()).unwrap_or("s1").to_string();

    // 1) 장 경로마다 바로 밑 절 · 바로 밑 장 (나온 순서)
    let mut units_by_path: Vec<(Vec<String>, Vec<usize>)> = Vec::new();
    let mut children_by_path: Vec<(Vec<String>, Vec<Vec<String>>)> = vec![(Vec::new(), Vec::new())];
    fn find_index<T>(list: &[(Vec<String>, T)], key: &[String]) -> Option<usize> {
        list.iter().position(|(path, _)| path.as_slice() == key)
    }
    for (unit_index, unit) in document.units.iter().enumerate() {
        let path: Vec<String> = if unit.chapter.is_empty() {
            Vec::new()
        } else {
            unit.chapter.split(" > ").map(|part| part.to_string()).collect()
        };
        match find_index(&units_by_path, &path) {
            Some(index) => units_by_path[index].1.push(unit_index),
            None => units_by_path.push((path.clone(), vec![unit_index])),
        }
        for depth in 1..=path.len() {
            let parent: Vec<String> = path[..depth - 1].to_vec();
            let node: Vec<String> = path[..depth].to_vec();
            if find_index(&children_by_path, &parent).is_none() {
                children_by_path.push((parent.clone(), Vec::new()));
            }
            if find_index(&children_by_path, &node).is_none() {
                children_by_path.push((node.clone(), Vec::new()));
            }
            let parent_index = find_index(&children_by_path, &parent).unwrap();
            if !children_by_path[parent_index].1.contains(&node) {
                children_by_path[parent_index].1.push(node);
            }
        }
    }
    let children_of = |node: &[String]| -> Vec<Vec<String>> {
        match find_index(&children_by_path, node) {
            Some(index) => children_by_path[index].1.clone(),
            None => Vec::new(),
        }
    };
    let units_of = |node: &[String]| -> Vec<usize> {
        match find_index(&units_by_path, node) {
            Some(index) => units_by_path[index].1.clone(),
            None => Vec::new(),
        }
    };

    // 2) 장마다 파일 이름 (나온 순서 번호 + 마지막 이름)
    let mut order: Vec<Vec<String>> = Vec::new();
    fn visit(node: &[String], children_of: &dyn Fn(&[String]) -> Vec<Vec<String>>, order: &mut Vec<Vec<String>>) {
        for child in children_of(node) {
            order.push(child.clone());
            visit(&child, children_of, order);
        }
    }
    visit(&[], &children_of, &mut order);
    let mut rel_path_by_node: Vec<(Vec<String>, String)> = Vec::new();
    for (index, node) in order.iter().enumerate() {
        let slug = take_chars(&make_slug(node.last().unwrap()), CHAPTER_SLUG_CHARS);
        let rel_path = format!("{}/{}/{:02}-{}.md", document.units_folder(), context.chapter_folder, index + 1, slug);
        rel_path_by_node.push((node.clone(), rel_path));
    }
    let rel_path_of = |node: &[String]| -> String {
        rel_path_by_node.iter().find(|(path, _)| path.as_slice() == node).map(|(_, rel)| rel.clone()).unwrap_or_default()
    };
    fn unit_count_under(
        node: &[String],
        units_of: &dyn Fn(&[String]) -> Vec<usize>,
        children_of: &dyn Fn(&[String]) -> Vec<Vec<String>>,
    ) -> usize {
        let mut count = units_of(node).len();
        for child in children_of(node) {
            count += unit_count_under(&child, units_of, children_of);
        }
        count
    }

    // 3) 장 파일 내용
    let mut chapter_concepts: Vec<ConceptDraft> = Vec::new();
    for node in &order {
        let mut child_lines: Vec<String> = Vec::new();
        for child in children_of(node) {
            child_lines.push(format!(
                "* [{}](</{}>) - 절 {}개",
                child.last().unwrap(),
                rel_path_of(&child),
                unit_count_under(&child, &units_of, &children_of)
            ));
        }
        let mut unit_lines: Vec<String> = Vec::new();
        for unit_index in units_of(node) {
            unit_lines.push(unit_list_line(document, &document.units[unit_index]));
        }

        let mut parts: Vec<String> = Vec::new();
        if node.len() > 1 {
            let parent = &node[..node.len() - 1];
            parts.push(format!("# 위 장\n\n* [{}](</{}>)", parent.last().unwrap(), rel_path_of(parent)));
        } else {
            parts.push(format!("# 위 장\n\n* [{}](</{}>)", document.display_name(), document.doc_rel_path()));
        }
        if !child_lines.is_empty() {
            parts.push(format!("# 아래 장\n\n{}", child_lines.join("\n")));
        }
        if !unit_lines.is_empty() {
            parts.push(format!("# 절\n\n{}", unit_lines.join("\n")));
        }
        parts.push(format!("[^{}]: {}", footnote_id, document.source.file_name));
        let mut body = parts.join("\n\n");

        let full_path = node.join(" > ");
        let count = unit_count_under(node, &units_of, &children_of);
        let mut meta = Map::new();
        meta.insert("type".into(), json!("Chapter"));
        meta.insert("title".into(), json!(node.last().unwrap()));
        meta.insert("description".into(), json!(format!("{} {} (절 {}개)", document.display_name(), full_path, count)));
        meta.insert("tags".into(), json!([document.name]));
        meta.insert("sources".into(), json!([Value::Object(source_entry.clone())]));
        meta.insert("status".into(), json!("stable"));
        meta.insert(host.ext("chapter"), json!(full_path));
        meta.insert(host.ext("regulation"), json!(format!("/{}", document.doc_rel_path())));
        meta.insert(host.ext("src"), Value::Object(src_info.clone()));
        // 각주 표시는 본문 첫 링크 뒤에 하나 (출처를 본문에서 가리킴)
        body = body.replacen(")\n", &format!(")[^{}]\n", footnote_id), 1);
        chapter_concepts.push(ConceptDraft { rel_path: rel_path_of(node), meta, body });
    }

    // 4) 문서 본문 줄 = 장 없는 절 + 장 나무 전체 (들여쓰기) → '문서 → 가장 작은 장 → 절' 3단계
    let mut top_lines: Vec<String> = Vec::new();
    for unit_index in units_of(&[]) {
        top_lines.push(unit_list_line(document, &document.units[unit_index]));
    }
    for node in &order {
        let indent = "  ".repeat(node.len() - 1);
        top_lines.push(format!(
            "{}* [{}](</{}>) - 절 {}개",
            indent,
            node.last().unwrap(),
            rel_path_of(node),
            unit_count_under(node, &units_of, &children_of)
        ));
    }
    (top_lines, chapter_concepts)
}

//------------------------------------------------------------------
// 구조를 개념 파일 내용으로 (문서 · 단위 · 장 · Reference)
// => generated · verified 는 writer 가 붙임
//------------------------------------------------------------------
pub fn render_structure_concepts(document: &DocumentStructure, context: &RenderContext) -> Vec<ConceptDraft> {
    let host = context.host;
    let mut concepts: Vec<ConceptDraft> = Vec::new();
    let source = &document.source;
    let footnote_id = "s1";
    let reference_rel_path = format!("{}/{}.md", context.sources_folder, document.reference_slug);
    let reference_link = format!("/{}", reference_rel_path);

    // 원본 정보 (x-…-src)
    let mut src_info = Map::new();
    src_info.insert("path".into(), json!(source.rel_path));
    src_info.insert("sha256".into(), json!(source.sha256));
    src_info.insert("sdp".into(), json!(document.parser_version));

    // 출처 항목 하나 (모든 구조 개념이 같은 원본을 가리킴)
    let mut source_entry = Map::new();
    source_entry.insert("id".into(), json!(footnote_id));
    source_entry.insert("resource".into(), json!(reference_link));
    source_entry.insert("title".into(), json!(source.file_name));
    if !document.effective_date.is_empty() {
        source_entry.insert("last_modified".into(), json!(document.effective_date));
    }

    // 태그 (주제가 있으면 더함 — 설계서 4.11)
    let mut tags: Vec<Value> = vec![json!(document.name)];
    if !document.domain.is_empty() && document.domain != document.name {
        tags.push(json!(document.domain));
    }

    //==============================================================
    // 1) 단위 (조항 · 절 · 사례)
    //==============================================================
    let mut unit_links: Vec<String> = Vec::new();
    for unit in &document.units {
        let unit_rel_path = document.unit_rel_path(unit);
        let label = unit.label();

        // description = '경조사지원규정(2012-01-01) 2 경조사 지원기준: 본문 앞부분…'
        let snippet = py_strip(&take_chars(&one_line(&unit.text), DESCRIPTION_SNIPPET_CHARS)).to_string();
        let mut description = format!("{} {}", document.display_name(), label);
        if !snippet.is_empty() {
            description.push_str(&format!(": {}", snippet));
        }

        let mut meta = Map::new();
        meta.insert("type".into(), json!(document.spec.unit_type));
        meta.insert("title".into(), json!(unit.title));
        meta.insert("description".into(), json!(description));
        meta.insert("tags".into(), Value::Array(tags.clone()));
        meta.insert("sources".into(), json!([Value::Object(source_entry.clone())]));
        meta.insert("status".into(), json!("stable"));
        if !unit.number.is_empty() {
            meta.insert(host.ext("number"), json!(unit.number));
        }
        if !unit.chapter.is_empty() {
            meta.insert(host.ext("chapter"), json!(unit.chapter));
        }
        meta.insert(host.ext("regulation"), json!(format!("/{}", document.doc_rel_path())));
        let mut unit_src = src_info.clone();
        if !unit.pages.is_empty() {
            unit_src.insert("pages".into(), json!(unit.pages));
        }
        meta.insert(host.ext("src"), Value::Object(unit_src));

        // 본문 = 원문 그대로 + 출처 각주
        let mut location = label.clone();
        if !unit.pages.is_empty() {
            if unit.pages[0] == unit.pages[1] {
                location.push_str(&format!(", {}쪽", unit.pages[0]));
            } else {
                location.push_str(&format!(", {}~{}쪽", unit.pages[0], unit.pages[1]));
            }
        }
        let body_text = if py_strip(&unit.body_md).is_empty() { "(본문 없음)".to_string() } else { unit.body_md.clone() };
        let body = format!(
            "# 본문\n\n{}\n\n원문: [{}](</{}>)[^{}]\n\n[^{}]: {}, {}.",
            body_text,
            document.display_name(),
            document.doc_rel_path(),
            footnote_id,
            footnote_id,
            source.file_name,
            location
        );
        concepts.push(ConceptDraft { rel_path: unit_rel_path, meta, body });

        // 문서 본문 목록 줄 (문서 파일 기준 상대 경로 — 같은 이름 폴더 안)
        let line = format!("* [{}](<{}/{}.md>) - {}", label, document.doc_slug, unit.slug, unit.chapter);
        unit_links.push(line.trim_end_matches(|ch: char| ch == ' ' || ch == '-').to_string());
    }

    //==============================================================
    // 2) 문서 (한 판)
    //==============================================================
    let kind_word = document.spec.unit_word.clone();
    let doc_description = if document.effective_date.is_empty() {
        format!("{} ({} {}개).", document.name, kind_word, document.units.len())
    } else {
        format!("{}의 {} 시행 판 ({} {}개).", document.name, document.effective_date, kind_word, document.units.len())
    };
    let mut doc_meta = Map::new();
    doc_meta.insert("type".into(), json!(document.spec.doc_type));
    doc_meta.insert("title".into(), json!(document.name));
    doc_meta.insert("description".into(), json!(doc_description));
    doc_meta.insert("tags".into(), Value::Array(tags.clone()));
    doc_meta.insert("sources".into(), json!([Value::Object(source_entry.clone())]));
    doc_meta.insert("status".into(), json!("stable"));
    doc_meta.insert(host.ext("name"), json!(document.name));
    if !document.effective_date.is_empty() {
        doc_meta.insert(host.ext("effective-date"), json!(document.effective_date));
    }
    if !document.domain.is_empty() {
        doc_meta.insert(host.ext("domain"), json!(document.domain));
    }
    doc_meta.insert(host.ext("src"), Value::Object(src_info.clone()));

    let mut overview_lines: Vec<String> = vec![format!("- 이름: {}", document.name)];
    if !document.effective_date.is_empty() {
        overview_lines.push(format!("- 시행일: {}", document.effective_date));
    }
    overview_lines.push(format!("- 원본: [{}](<{}>)[^{}]", source.file_name, reference_link, footnote_id));

    // 절이 많은 문서(사례집)는 장별 목록
    let mut list_title = kind_word.clone();
    let mut list_lines = unit_links;
    if uses_chapter_index(document, context) {
        let (top_lines, chapter_concepts) = build_chapter_concepts(document, &source_entry, &src_info, context);
        list_lines = top_lines;
        concepts.extend(chapter_concepts);
        list_title = context.chapter_folder.clone();
    }
    let doc_body = format!(
        "# 개요\n\n{}\n\n# {}\n\n{}\n\n[^{}]: {}",
        overview_lines.join("\n"),
        list_title,
        list_lines.join("\n"),
        footnote_id,
        source.file_name
    );
    concepts.push(ConceptDraft { rel_path: document.doc_rel_path(), meta: doc_meta, body: doc_body });

    //==============================================================
    // 3) 원본 파일 (Reference) — 출처의 닻
    //==============================================================
    let mut reference_src = src_info.clone();
    reference_src.insert("format".into(), json!(document.parse_format));
    if let Some(pages) = document.page_count {
        reference_src.insert("pages".into(), json!(pages));
    }
    let dataset_uri = format!("{}:{}", host.source_scheme, source.rel_path); // 스킴이 있어 번들 밖(외부) 값
    let mut reference_meta = Map::new();
    reference_meta.insert("type".into(), json!("Reference"));
    reference_meta.insert("title".into(), json!(source.file_name));
    reference_meta.insert("description".into(), json!(format!("원본 파일 {} ({}).", source.rel_path, document.parse_format)));
    reference_meta.insert("resource".into(), json!(dataset_uri));
    reference_meta.insert("tags".into(), json!([document.name]));
    reference_meta.insert("sources".into(), json!([{"id": "f1", "resource": dataset_uri, "title": source.file_name}]));
    reference_meta.insert("status".into(), json!("stable"));
    reference_meta.insert(host.ext("src"), Value::Object(reference_src));
    let reference_body = format!(
        "# 파일\n\n- 경로: `{}` ({})\n- 형식: {}\n- SHA-256: `{}`\n- 원본 위치: {}[^f1]\n\n# 이 파일에서 나온 개념\n\n* [{}](</{}>) - {}\n\n[^f1]: {}",
        source.rel_path,
        host.source_path_note,
        document.parse_format,
        source.sha256,
        host.source_location,
        document.display_name(),
        document.doc_rel_path(),
        doc_description,
        source.rel_path
    );
    concepts.push(ConceptDraft { rel_path: reference_rel_path, meta: reference_meta, body: reference_body });
    concepts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paragraph(text: &str) -> Block {
        make_block("paragraph", None, text, Some(&json!(1)))
    }
    fn heading(level: i64, text: &str) -> Block {
        make_block("heading", Some(level), text, Some(&json!(1)))
    }

    #[test]
    fn headings() {
        assert_eq!(split_heading("제5조(감사인의 자격)"), ("제5조".into(), "감사인의 자격".into()));
        assert_eq!(split_heading("제2조의2 (정의)"), ("제2조의2".into(), "정의".into()));
        assert_eq!(split_heading("1. 적용대상"), ("1".into(), "적용대상".into()));
        assert_eq!(split_heading("부     칙"), ("".into(), "부칙".into()));
        assert_eq!(normalize_chapter("제 3장 감사계획과 실시"), "제3장 감사계획과 실시");
        assert_eq!(normalize_chapter("제1장 총 칙"), "제1장 총칙");
    }

    #[test]
    fn regulation_units() {
        let blocks = vec![
            heading(1, "경조사지원규정"),
            heading(2, "제1장 총칙"),
            heading(3, "제1조(목적)"),
            paragraph("이 규정은 목적을 정한다."),
            heading(3, "제2조(정의)"),
            paragraph("용어의 뜻은 다음과 같다."),
            heading(3, "부 칙"),
            paragraph("이 규정은 2012년 1월 1일부터 시행한다."),
        ];
        let (units, level, has_articles) = split_into_units(&blocks, true);
        assert_eq!(level, Some(3));
        assert!(has_articles);
        assert_eq!(units.len(), 3);
        assert_eq!(units[0].chapter, "제1장 총칙");
        assert_eq!(units[2].title, "부칙");
        assert_eq!(units[2].chapter, "");
        assert_eq!(latest_date_in(&plain_text_of(&units[2].blocks)), "2012-01-01");
    }

    #[test]
    fn promoted_articles() {
        let blocks = vec![
            paragraph("제1조(목적) 이 규정은 목적을 정한다."),
            paragraph("제2조(정의) 용어는 다음과 같다."),
            paragraph("제3조（적용） 모두에게 적용한다."),
        ];
        let promoted = promote_paragraph_articles(&blocks);
        assert_eq!(block_text(&promoted[0]), "제1조(목적)");
        assert_eq!(block_text(&promoted[4]), "제3조（적용）");
        assert_eq!(block_text(&promoted[5]), "모두에게 적용한다.");
    }

    #[test]
    fn case_units() {
        let mut blocks = vec![heading(1, "Ⅰ. 총론")];
        for number in 1..=12 {
            blocks.push(paragraph(&format!("Q{} 질문 {} 인가?", number, number)));
            blocks.push(paragraph(&format!("답 {} 입니다.", number)));
        }
        let units = split_into_case_units(&blocks).unwrap();
        assert_eq!(units.len(), 12);
        assert_eq!(units[0].number, "Q1");
        assert_eq!(units[0].chapter, "Ⅰ. 총론");
    }
}
