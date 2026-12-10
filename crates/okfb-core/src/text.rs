//----------------------------------------------------------------------
// 글 처리 도구 — Python 기준 구현(okf_gen · okf.io)과 글자 하나까지 같은 결과를 내기 위한 함수들
// - Python str 의 strip() · split() · isspace() · len() · [:N] 와 같게 동작한다
//   => Rust 의 trim() 은 \x1c~\x1f 를 공백으로 보지 않아 결과가 달라질 수 있어 따로 만든다
// - 글자 수는 모두 '유니코드 코드 포인트' 단위 (Python len 과 같음)
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// use okfb_core::text::{nfc, make_slug, py_strip};
// let slug = make_slug("제5조(감사인의 자격)");   // "제5조(감사인의-자격)"
//--------------------------------------------------------------------------------

use once_cell::sync::Lazy;
use regex::Regex;
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
pub const MAX_SLUG_CHARS: usize = 80; // 파일 이름(확장자 뺀) 최대 글자 수 (설계서 3.3)
pub const SLUG_HASH_CHARS: usize = 6; // 잘라 낼 때 붙이는 해시 글자 수
pub const FORBIDDEN_SLUG_CHARS: &str = "/\\:*?\"<>|#%"; // 파일 이름에 쓰지 않는 글자 (OS · URL 에서 문제)

static SPACE_RUN: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+").unwrap()); // 공백 덩어리
static DASH_RUN: Lazy<Regex> = Lazy::new(|| Regex::new(r"-{2,}").unwrap()); // '-' 두 개 이상

//------------------------------------------------------------------
// Python str.isspace() 와 같은 공백 판정
// => 유니코드 Zs + 양방향 WS · B · S 종류 (\x1c~\x1f 포함 — Rust char::is_whitespace 와 다른 점)
// -in : ch = '\u{3000}'
// -out: bool
//------------------------------------------------------------------
pub fn is_py_space(ch: char) -> bool {
    match ch {
        '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r' => true, // 제어 공백
        '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{1f}' => true, // 구분 문자 (Python 만 공백으로 봄)
        ' ' | '\u{85}' | '\u{a0}' | '\u{1680}' => true,
        '\u{2000}'..='\u{200a}' => true, // 여러 폭의 공백
        '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => true,
        _ => false,
    }
}

//------------------------------------------------------------------
// Python str.strip() (인자 없음) 과 같게 앞뒤 공백 지우기
// -in : text = '  경조금 \n'
// -out: &str = '경조금'
//------------------------------------------------------------------
pub fn py_strip(text: &str) -> &str {
    text.trim_matches(is_py_space)
}

//------------------------------------------------------------------
// Python str.split() (인자 없음) — 공백 덩어리로 나누고 빈 조각은 버림
// -in : text = '부     칙'
// -out: Vec<&str> = ['부', '칙']
//------------------------------------------------------------------
pub fn py_split(text: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = Vec::new();
    for part in text.split(is_py_space) {
        if !part.is_empty() {
            parts.push(part); // 빈 조각(공백이 이어진 곳)은 버림
        }
    }
    parts
}

//------------------------------------------------------------------
// 글자 수 (Python len)
// -in : text = '경조금'
// -out: usize = 3
//------------------------------------------------------------------
pub fn char_len(text: &str) -> usize {
    text.chars().count()
}

//------------------------------------------------------------------
// 앞에서 N 글자 (Python text[:N])
// -in : text = '공직자의 아들 돌잔치에 …', count = 5
// -out: String = '공직자의 '
//------------------------------------------------------------------
pub fn take_chars(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

//------------------------------------------------------------------
// N 글자 뒤부터 (Python text[N:])
//------------------------------------------------------------------
pub fn skip_chars(text: &str, count: usize) -> String {
    text.chars().skip(count).collect()
}

//------------------------------------------------------------------
// 한글 정규화 (NFC) => macOS 는 파일 이름을 NFD(자모 분리)로 줄 때가 있어 같은 글자가 다른 문자열이 된다
// -in : text = '경조사'(NFD 일 수도 있음)
// -out: String = NFC 로 바꾼 글
//------------------------------------------------------------------
pub fn nfc(text: &str) -> String {
    text.nfc().collect()
}

//------------------------------------------------------------------
// sha256 16진수 (글)
// -in : text = '제5조(감사인의 자격)'
// -out: String = 64자리 16진수
//------------------------------------------------------------------
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest.iter() {
        hex.push_str(&format!("{:02x}", byte)); // 바이트 하나 = 16진수 두 자리
    }
    hex
}

//------------------------------------------------------------------
// 개념 파일 이름(slug) 만들기 (설계서 3.3 — okf.io.make_slug 와 같음)
// => 공백은 '-', 금지 문자는 지움, 너무 길면 자르고 '~해시6자' 를 붙인다
// -in : text = '제5조(감사인의 자격)'
// -out: String = '제5조(감사인의-자격)'  (빈 글이면 'untitled')
//------------------------------------------------------------------
pub fn make_slug(text: &str) -> String {
    // 1) NFC 로 맞추고 앞뒤 공백 지우기
    let normalized_full = nfc(text);
    let normalized = py_strip(&normalized_full).to_string();

    // 2) 금지 문자 지우기
    let mut cleaned = String::new();
    for ch in normalized.chars() {
        if FORBIDDEN_SLUG_CHARS.contains(ch) {
            continue; // 금지 문자는 버림
        }
        cleaned.push(ch);
    }

    // 3) 공백(여러 개 포함)을 '-' 하나로, 앞뒤 '-' · '.' 지우기 (.으로 시작하면 번들에서 빠짐 §3.2)
    let spaced = SPACE_RUN.replace_all(&cleaned, "-").to_string();
    let dashed = DASH_RUN.replace_all(&spaced, "-").to_string();
    let trimmed = dashed.trim_matches(|ch: char| ch == '-' || ch == '.').to_string();

    // 4) 비었으면 기본 이름
    if trimmed.is_empty() {
        return "untitled".to_string();
    }

    // 5) 너무 길면 자르고 원문 해시를 붙여 서로 다른 이름이 겹치지 않게
    if char_len(&trimmed) > MAX_SLUG_CHARS {
        let digest = sha256_hex(normalized.as_bytes());
        let short_hash = &digest[..SLUG_HASH_CHARS];
        return format!("{}~{}", take_chars(&trimmed, MAX_SLUG_CHARS), short_hash);
    }
    trimmed
}

//------------------------------------------------------------------
// 공백 덩어리를 공백 하나로 (Python re.sub(r"\s+", " ", text))
//------------------------------------------------------------------
pub fn collapse_spaces(text: &str) -> String {
    SPACE_RUN.replace_all(text, " ").to_string()
}

//------------------------------------------------------------------
// 글 앞에서 접두어 떼기 (있을 때만)
//------------------------------------------------------------------
pub fn strip_prefix_owned(text: &str, prefix: &str) -> Option<String> {
    text.strip_prefix(prefix).map(|rest| rest.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_basic() {
        assert_eq!(make_slug("제5조(감사인의 자격)"), "제5조(감사인의-자격)");
        assert_eq!(make_slug("  "), "untitled");
        assert_eq!(make_slug("a / b"), "a-b");
        assert_eq!(make_slug(".hidden"), "hidden");
    }

    #[test]
    fn strip_and_split() {
        assert_eq!(py_strip("\u{1c} 가 \u{3000}"), "가");
        assert_eq!(py_split("부     칙"), vec!["부", "칙"]);
    }
}
