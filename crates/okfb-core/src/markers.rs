//----------------------------------------------------------------------
// 절 표시 꼴 모음 (설계서 4.2) — 문서마다 규칙을 짜지 않고, 꼴은 여기 한 곳에만 둔다
// - LLM 은 이 꼴 이름 중에서 단위 · 장 표시를 고른다 (닫힌 목록)
// - 꼴 이름 : article · chapter · q_number · case · roman · numbered · decimal · korean_order · circled
//             + heading_level:N · page · slide · whole (블록 성질로 정하는 것)
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let family = MarkerFamily::parse("heading_level:2")?;
// if family.matches(&block) { … }
//--------------------------------------------------------------------------------

use once_cell::sync::Lazy;
use regex::Regex;

use crate::structure::{block_level, block_text, block_type, looks_like_toc_line, Block};
use crate::text::char_len;

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
pub const TEXT_FAMILIES: &[&str] = &["article", "chapter", "q_number", "case", "roman", "numbered", "decimal", "korean_order", "circled"]; // 글 꼴
pub const BLOCK_FAMILIES: &[&str] = &["heading_level:N", "page", "slide", "whole"]; // 블록 성질 꼴
const SHORT_TITLE_CHARS: usize = 60; // 제목 꼴(번호 · 로마 숫자 …)은 문단이면 이보다 짧아야 표시로 봄
const CASE_HEADER_CHARS: usize = 80; // '사례 N 제목' 문단 길이 상한

static ARTICLE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*제\s*\d+\s*조(?:\s*의\s*\d+)?").unwrap());
static CHAPTER: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*제\s*\d+\s*(장|절|편|관)(\s|$)").unwrap());
static Q_NUMBER: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*Q\s*\d+\s*[.:)]?|^.{0,30}?\s*Q\s*\d+\s*$").unwrap());
static CASE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*(?:사례|문)\s*\d+").unwrap());
static ROMAN: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^\s*(?:[ⅠⅡⅢⅣⅤⅥⅦⅧⅨⅩⅪⅫ]+|(?:XII|XI|X|IX|VIII|VII|VI|V|IV|III|II|I)\s*[.．])").unwrap()
});
// [bong][2026-12-10] numbered = '1. 목적' (한 단계), decimal = '3.1 …' · '11.1.1 …' (하위 번호) 로 나눔
// => 하나로 두면 동호회규정이 '5.1 …' 본문 항목까지 단위로 잘려 17 → 48 개가 됨
static NUMBERED: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*\d{1,3}\.\s+\S").unwrap());
static DECIMAL: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*\d{1,3}(?:\.\d{1,3})+\.?\s+\S").unwrap());
static KOREAN_ORDER: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*[가-하]\s*[.)]\s*\S").unwrap());
static CIRCLED: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*[①-⑳]").unwrap());
pub static DATE_LIKE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\d{4}\s*[.년-]\s*\d{1,2}").unwrap()); // 요약표 참고용

//------------------------------------------------------------------
// 꼴 하나
//------------------------------------------------------------------
#[derive(Debug, Clone, PartialEq)]
pub enum MarkerFamily {
    Text(String),       // 글 꼴 ('article' …)
    HeadingLevel(i64),  // 이 수준의 제목 블록
    Page,               // 쪽마다 (pptx 슬라이드 포함)
    Whole,              // 문서 전체가 한 단위
}

impl MarkerFamily {
    //------------------------------------------------------------------
    // 이름 → 꼴 ('heading_level:2' · 'slide' 는 page 와 같음)
    // -out: Ok(꼴) | Err('모르는 표시 …')
    //------------------------------------------------------------------
    pub fn parse(name: &str) -> Result<MarkerFamily, String> {
        let trimmed = name.trim();
        if TEXT_FAMILIES.contains(&trimmed) {
            return Ok(MarkerFamily::Text(trimmed.to_string()));
        }
        if trimmed == "page" || trimmed == "slide" {
            return Ok(MarkerFamily::Page);
        }
        if trimmed == "whole" {
            return Ok(MarkerFamily::Whole);
        }
        if let Some(level_text) = trimmed.strip_prefix("heading_level:") {
            if let Ok(level) = level_text.trim().parse::<i64>() {
                if (1..=9).contains(&level) {
                    return Ok(MarkerFamily::HeadingLevel(level));
                }
            }
        }
        Err(format!("모르는 표시: {}", name))
    }

    //------------------------------------------------------------------
    // 꼴 이름 (잠금 파일 · 결과에 씀)
    //------------------------------------------------------------------
    pub fn name(&self) -> String {
        match self {
            MarkerFamily::Text(name) => name.clone(),
            MarkerFamily::HeadingLevel(level) => format!("heading_level:{}", level),
            MarkerFamily::Page => "page".to_string(),
            MarkerFamily::Whole => "whole".to_string(),
        }
    }

    //------------------------------------------------------------------
    // 블록 하나가 이 꼴의 표시인지
    //------------------------------------------------------------------
    pub fn matches(&self, block: &Block) -> bool {
        let kind = block_type(block);
        let is_text_block = kind == "paragraph" || kind == "heading" || kind == "list_item";
        match self {
            MarkerFamily::HeadingLevel(level) => kind == "heading" && block_level(block) == *level,
            MarkerFamily::Page | MarkerFamily::Whole => false, // 블록 하나로 정하지 않음
            MarkerFamily::Text(name) => {
                if !is_text_block {
                    return false;
                }
                let text = block_text(block);
                if text.is_empty() || looks_like_toc_line(&text) {
                    return false; // 목차 줄은 표시가 아님
                }
                text_family_matches(name, &text, kind == "heading")
            }
        }
    }
}

//------------------------------------------------------------------
// 글 꼴 하나가 글에 맞는지
// -in : family = 'numbered', text = '1. 적용대상', is_heading = 제목 블록인지 (제목이면 길이 제한 없음)
//------------------------------------------------------------------
pub fn text_family_matches(family: &str, text: &str, is_heading: bool) -> bool {
    let is_short = is_heading || char_len(text) <= SHORT_TITLE_CHARS;
    match family {
        "article" => ARTICLE.is_match(text),
        "chapter" => CHAPTER.is_match(text) && is_short,
        "q_number" => Q_NUMBER.is_match(text),
        "case" => CASE.is_match(text) && (is_heading || char_len(text) <= CASE_HEADER_CHARS),
        "roman" => ROMAN.is_match(text) && is_short,
        "numbered" => NUMBERED.is_match(text) && is_short,
        "decimal" => DECIMAL.is_match(text) && is_short,
        "korean_order" => KOREAN_ORDER.is_match(text) && is_short,
        "circled" => CIRCLED.is_match(text) && is_short,
        _ => false,
    }
}

//------------------------------------------------------------------
// 블록이 맞는 글 꼴 이름들 (요약표의 patterns 세기)
//------------------------------------------------------------------
pub fn text_families_of(block: &Block) -> Vec<&'static str> {
    let mut families: Vec<&'static str> = Vec::new();
    for family in TEXT_FAMILIES {
        let marker = MarkerFamily::Text(family.to_string());
        if marker.matches(block) {
            families.push(family);
        }
    }
    families
}

//------------------------------------------------------------------
// 블록 번호 글 ('L0012')
//------------------------------------------------------------------
pub fn line_id(index: usize) -> String {
    format!("L{:04}", index)
}

//------------------------------------------------------------------
// 'L0012' → 12
//------------------------------------------------------------------
pub fn parse_line_id(text: &str) -> Option<usize> {
    let trimmed = text.trim();
    let digits = trimmed.strip_prefix('L').or_else(|| trimmed.strip_prefix('l'))?;
    digits.parse::<usize>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families() {
        assert!(text_family_matches("article", "제5조(감사인의 자격) 감사인은", false));
        assert!(text_family_matches("case", "사례 107 사교 의례", false));
        assert!(text_family_matches("q_number", "Q77 공직자의 …", false));
        assert!(text_family_matches("roman", "Ⅲ. 금품등의 수수 금지", false));
        assert!(text_family_matches("numbered", "2. 경조사 지원기준", false));
        assert!(text_family_matches("korean_order", "나. 신청 절차", false));
        assert!(!text_family_matches("numbered", "2024년 계획", false));
        assert!(!text_family_matches("numbered", "3.1 동호회라 함은", false));
        assert!(text_family_matches("decimal", "3.1 동호회라 함은", false));
        assert!(text_family_matches("decimal", "11.1.1 동호회 활동일지", false));
        assert!(!text_family_matches("decimal", "2. 적용범위", false));
        assert_eq!(MarkerFamily::parse("heading_level:2").unwrap(), MarkerFamily::HeadingLevel(2));
        assert!(MarkerFamily::parse("magic").is_err());
        assert_eq!(parse_line_id("L0012"), Some(12));
    }
}
