//----------------------------------------------------------------------
// ③ 문서 요약표 (설계서 4.2, 규칙) — LLM 에 문서 전체 대신 넣는 판단 재료
// - 파일 이름 · 형식 · 쪽 수 · 메타 제목 · 첫 쪽 글 · 목차 줄 · 제목 목록 · 꼴별 개수와 보기
// - 블록마다 번호(L0012)를 붙인다. LLM 은 보기를 이 번호로 고르고, 코드가 번호로 원문을 찾아 확인한다
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let card = build_profile(&source.file_name, &parse_result, &options.profile);
// println!("{}", serde_json::to_string_pretty(&card)?);
//--------------------------------------------------------------------------------

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

use crate::markers::{line_id, text_families_of, DATE_LIKE, TEXT_FAMILIES};
use crate::options::ProfileOptions;
use crate::rule::blocks_of;
use crate::structure::{block_level, block_page, block_text, block_type, clean_text, looks_like_toc_line, Block};
use crate::text::{char_len, take_chars};

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
pub const PROFILE_VERSION: &str = "p1"; // 요약표 꼴을 바꾸면 올린다 (계획 캐시 키)
const LINE_TEXT_CHARS: usize = 80; // 요약표에 넣는 한 줄 글 길이 상한
const MAX_TOC_LINES: usize = 20; // 목차 줄 상한

//------------------------------------------------------------------
// 보기 고르기 — 앞 · 가운데 · 뒤가 고루 들어가게
// -in : indexes = 꼴에 맞는 블록 번호들, count = 보기 수
//------------------------------------------------------------------
fn spread_samples(indexes: &[usize], count: usize) -> Vec<usize> {
    if indexes.len() <= count {
        return indexes.to_vec();
    }
    let mut picked: Vec<usize> = Vec::new();
    for step in 0..count {
        let position = if count == 1 { 0 } else { step * (indexes.len() - 1) / (count - 1) };
        if !picked.contains(&indexes[position]) {
            picked.push(indexes[position]);
        }
    }
    picked
}

//------------------------------------------------------------------
// 한 줄 글 ('L0012 사례 1 공공기관의 범위')
//------------------------------------------------------------------
fn line_text(blocks: &[Block], index: usize) -> String {
    let text = block_text(&blocks[index]).replace('\n', " ");
    take_chars(&text, LINE_TEXT_CHARS)
}

//------------------------------------------------------------------
// 문서 요약표 만들기
// -in : file_name = '청탁금지법_Q&A_사례집.pdf', parse_result = sdp 결과, options = 요약표 옵션
// -out: Value (설계서 4.2 꼴)
//------------------------------------------------------------------
pub fn build_profile(file_name: &str, parse_result: &Map<String, Value>, options: &crate::options::ProfileOptions) -> Value {
    let blocks = blocks_of(parse_result);

    // 1) 첫 쪽 글 (첫 쪽 번호의 블록들, 없으면 앞에서부터) — 글자 수 상한까지
    let first_page = blocks.iter().filter_map(block_page).min();
    let mut first_page_text = String::new();
    for block in &blocks {
        let same_page = match first_page {
            Some(page) => block_page(block) == Some(page) || block_page(block).is_none(),
            None => true,
        };
        if !same_page {
            continue;
        }
        let text = block_text(block);
        if text.is_empty() {
            continue;
        }
        if !first_page_text.is_empty() {
            first_page_text.push('\n');
        }
        first_page_text.push_str(&text);
        if char_len(&first_page_text) >= options.first_page_chars {
            break;
        }
    }
    let first_page_text = take_chars(&first_page_text, options.first_page_chars);

    // 2) 목차 줄 · 제목 목록 · 제목 수준별 개수
    let mut toc_lines: Vec<String> = Vec::new();
    let mut headings: Vec<Value> = Vec::new();
    let mut heading_levels: BTreeMap<String, usize> = BTreeMap::new();
    let mut first_heading = String::new();
    for (index, block) in blocks.iter().enumerate() {
        let text = block_text(block);
        let is_toc = block_type(block) == "toc" || looks_like_toc_line(&text);
        if is_toc && !text.is_empty() && toc_lines.len() < MAX_TOC_LINES {
            toc_lines.push(take_chars(&text, LINE_TEXT_CHARS));
        }
        if block_type(block) != "heading" || text.is_empty() {
            continue;
        }
        let level = block_level(block);
        *heading_levels.entry(level.to_string()).or_insert(0) += 1;
        if first_heading.is_empty() {
            first_heading = take_chars(&text, LINE_TEXT_CHARS);
        }
        if headings.len() < options.max_headings {
            headings.push(json!([level, line_id(index), line_text(&blocks, index)]));
        }
    }

    // 3) 꼴별 개수 · 보기
    let mut family_indexes: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut date_indexes: Vec<usize> = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        for family in text_families_of(block) {
            family_indexes.entry(family).or_default().push(index);
        }
        if DATE_LIKE.is_match(&block_text(block)) && char_len(&block_text(block)) <= LINE_TEXT_CHARS {
            date_indexes.push(index);
        }
    }
    let mut patterns = Map::new();
    let mut lines = Map::new(); // 보기로 쓴 블록 번호 → 글
    for family in TEXT_FAMILIES {
        let indexes = family_indexes.get(family).cloned().unwrap_or_default();
        let mut samples: Vec<Value> = Vec::new();
        for index in spread_samples(&indexes, options.pattern_samples) {
            samples.push(json!(format!("{} {}", line_id(index), line_text(&blocks, index))));
            if lines.len() < options.max_lines {
                lines.insert(line_id(index), json!(line_text(&blocks, index)));
            }
        }
        patterns.insert(family.to_string(), json!({"count": indexes.len(), "samples": samples}));
    }
    let date_samples: Vec<Value> = spread_samples(&date_indexes, options.pattern_samples)
        .into_iter()
        .map(|index| json!(format!("{} {}", line_id(index), line_text(&blocks, index))))
        .collect();
    patterns.insert("date".to_string(), json!({"count": date_indexes.len(), "samples": date_samples}));

    // 4) 쪽 수 · 형식
    let pages = match parse_result.get("pages") {
        Some(Value::Number(number)) => json!(number),
        _ => Value::Null,
    };
    let format = match parse_result.get("format") {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    };
    json!({
        "file_name": file_name,
        "format": format,
        "pages": pages,
        "blocks": blocks.len(),
        "meta_title": clean_text(parse_result.get("title")),
        "first_heading": first_heading,
        "first_page": first_page_text,
        "toc": toc_lines,
        "heading_levels": heading_levels,
        "headings": headings,
        "lines": lines,
        "patterns": patterns,
    })
}

//------------------------------------------------------------------
// 요약표 옵션 기본값 (CLI · 시험용)
//------------------------------------------------------------------
pub fn default_profile_options() -> ProfileOptions {
    ProfileOptions::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spread() {
        assert_eq!(spread_samples(&[1, 2], 3), vec![1, 2]);
        assert_eq!(spread_samples(&[10, 20, 30, 40, 50], 3), vec![10, 30, 50]);
    }
}
