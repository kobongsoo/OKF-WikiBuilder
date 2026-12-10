//----------------------------------------------------------------------
// ⑦ 인용 검사 (설계서 4.8) — LLM 이 낸 주장의 인용문이 원문 단위에 정말 있는지 본다 (okf_gen.quote_check 를 옮김)
// - 비교 전에 정규화 : NFC, 공백 · 표 구분자(|) · 구분 줄(---) · 마크다운 기호 지움
//   => 표 한 줄 '| 경 사 | 본인 결혼 | 5 | 500,000 |' 을 '경사본인결혼5500,000' 처럼 비교
// - 숫자 검사 : 주장 글의 숫자(쉼표 뺀)가 모두 원문 글에 있어야 한다 (금액 · 일수를 지어내는 것 막기)
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let (ok, reason) = check_claim("본인 결혼 시 50만 원", "| 경 사 | 본인 결혼 | 5 | 500,000 |", &unit_text);
//--------------------------------------------------------------------------------

use once_cell::sync::Lazy;
use regex::Regex;

use crate::text::{char_len, nfc};

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
pub const MIN_QUOTE_CHARS: usize = 4; // 정규화한 인용문이 이보다 짧으면 근거로 인정하지 않음 (한두 글자는 어디에나 있음)
static NUMBER_PATTERN: Lazy<Regex> = Lazy::new(|| Regex::new(r"\d[\d,]*(?:\.\d+)?").unwrap()); // 500,000 · 3.5 · 10
static TABLE_RULE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\|?\s*:?-{3,}:?\s*").unwrap()); // 표 구분 줄 '|---|'
static MARKUP_CHARS: Lazy<Regex> = Lazy::new(|| Regex::new(r#"[\s|*_`>#~“”"‘’'·•]"#).unwrap()); // 공백 · 표 · 마크다운 기호 · 따옴표

//------------------------------------------------------------------
// 비교용 정규화
// -in : text = '| 경 사 | 본인 결혼 | 5 | 500,000 |'
// -out: String = '경사본인결혼5500,000'
//------------------------------------------------------------------
pub fn normalize_for_match(text: &str) -> String {
    let normalized = nfc(text).replace('\u{a0}', " "); // 줄바꿈 없는 공백
    let without_rules = TABLE_RULE.replace_all(&normalized, "").to_string();
    MARKUP_CHARS.replace_all(&without_rules, "").to_string()
}

//------------------------------------------------------------------
// 숫자 목록 (쉼표 뺀)
// -in : text = '경조금 500,000원, 휴가 5일'
// -out: Vec = ['500000', '5']
//------------------------------------------------------------------
pub fn numbers_in(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for number in NUMBER_PATTERN.find_iter(text) {
        found.push(number.as_str().replace(',', ""));
    }
    found
}

//------------------------------------------------------------------
// 주장 하나 검사
// -in : claim_text = 주장 글, quote = 원문 인용, unit_text = 인용한 단위의 본문 (마크다운)
// -out: (ok:bool, reason:String) — reason = '' | 'empty_quote' | 'short_quote' | 'quote_not_found' | 'number_not_found:500000'
//------------------------------------------------------------------
pub fn check_claim(claim_text: &str, quote: &str, unit_text: &str) -> (bool, String) {
    let normalized_quote = normalize_for_match(quote);
    let normalized_unit = normalize_for_match(unit_text);

    // 1) 인용문이 있어야
    if normalized_quote.is_empty() {
        return (false, "empty_quote".to_string());
    }
    if char_len(&normalized_quote) < MIN_QUOTE_CHARS {
        return (false, "short_quote".to_string());
    }
    // 2) 인용문이 단위에 그대로 있어야
    if !normalized_unit.contains(&normalized_quote) {
        return (false, "quote_not_found".to_string());
    }
    // 3) 주장 글의 숫자가 단위 글에 있어야 (쉼표 · 공백을 뺀 글에서 찾음)
    let unit_digits_text = normalized_unit.replace(',', "");
    for number in numbers_in(claim_text) {
        if !unit_digits_text.contains(&number) {
            return (false, format!("number_not_found:{}", number));
        }
    }
    (true, String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claims() {
        let unit = "### 지급 기준\n\n| 구분 | 내용 | 일수 | 금액 |\n|---|---|---|---|\n| 경 사 | 본인 결혼 | 5 | 500,000 |";
        assert_eq!(check_claim("본인 결혼 시 500,000원", "| 경 사 | 본인 결혼 | 5 | 500,000 |", unit), (true, String::new()));
        assert_eq!(check_claim("본인 결혼 시 700,000원", "본인 결혼 | 5", unit).1, "number_not_found:700000");
        assert_eq!(check_claim("x", "결혼", unit).1, "short_quote");
        assert_eq!(check_claim("x", "자녀 결혼 축하", unit).1, "quote_not_found");
    }
}
