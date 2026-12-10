//----------------------------------------------------------------------
// YAML 읽기 · 쓰기 — 개념 파일 앞머리(frontmatter)용
// - 쓰기 : PyYAML safe_dump(sort_keys=False, allow_unicode=True, width=100000, default_flow_style=False) 와
//          글자 하나까지 같은 출력을 낸다 (Python 기준 번들과 git diff 가 생기지 않게)
//   => 따옴표 규칙은 PyYAML emitter.analyze_scalar · choose_scalar_style 와 resolver(YAML 1.1 암묵 형) 를 옮김
// - 읽기 : yaml-rust2 로 읽어 serde_json::Value 로 바꾼다 (날짜 · 시각은 글 그대로)
// - 출처 : https://github.com/yaml/pyyaml/blob/main/lib/yaml/emitter.py · resolver.py
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// use okfb_core::yaml::{dump_yaml, load_yaml_mapping};
// let text = dump_yaml(&meta);                       // "type: Article\ntitle: …\n"
// let meta = load_yaml_mapping("type: Article\n")?;  // serde_json::Map
//--------------------------------------------------------------------------------

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{Map, Value};
use yaml_rust2::{Yaml, YamlLoader};

//----------------------------------------------------------------------
// 전역 상수 — PyYAML resolver 의 YAML 1.1 암묵 형 (plain 글이 글이 아닌 값으로 읽히면 따옴표를 붙여야 함)
//----------------------------------------------------------------------
static RESOLVE_BOOL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^(?:yes|Yes|YES|no|No|NO|true|True|TRUE|false|False|FALSE|on|On|ON|off|Off|OFF)$").unwrap()
});
static RESOLVE_FLOAT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"^(?:[-+]?(?:[0-9][0-9_]*)\.[0-9_]*(?:[eE][-+][0-9]+)?",
        r"|\.[0-9][0-9_]*(?:[eE][-+][0-9]+)?",
        r"|[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*",
        r"|[-+]?\.(?:inf|Inf|INF)",
        r"|\.(?:nan|NaN|NAN))$"
    ))
    .unwrap()
});
static RESOLVE_INT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"^(?:[-+]?0b[0-1_]+",
        r"|[-+]?0[0-7_]+",
        r"|[-+]?(?:0|[1-9][0-9_]*)",
        r"|[-+]?0x[0-9a-fA-F_]+",
        r"|[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+)$"
    ))
    .unwrap()
});
static RESOLVE_NULL: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(?:~|null|Null|NULL|)$").unwrap());
static RESOLVE_TIMESTAMP: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"^(?:[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]",
        r"|[0-9][0-9][0-9][0-9]-[0-9][0-9]?-[0-9][0-9]?",
        r"(?:[Tt]|[ \t]+)[0-9][0-9]?",
        r":[0-9][0-9]:[0-9][0-9](?:\.[0-9]*)?",
        r"(?:[ \t]*(?:Z|[-+][0-9][0-9]?(?::[0-9][0-9])?))?)$"
    ))
    .unwrap()
});

//------------------------------------------------------------------
// plain 으로 쓴 글이 글(str)로 읽히는지 (PyYAML Resolver.resolve — 첫 글자로 후보를 고른 뒤 정규식)
// -in : text = '0.3'
// -out: bool = false (float 으로 읽힘 → 따옴표 필요)
//------------------------------------------------------------------
fn resolves_to_str(text: &str) -> bool {
    // 빈 글은 null 로 읽힘
    if text.is_empty() {
        return false;
    }
    let first = text.chars().next().unwrap();
    // 첫 글자별 후보 (PyYAML 이 등록한 first 목록과 같음)
    if "yYnNtTfFoO".contains(first) && RESOLVE_BOOL.is_match(text) {
        return false;
    }
    if "-+0123456789.".contains(first) && RESOLVE_FLOAT.is_match(text) {
        return false;
    }
    if "-+0123456789".contains(first) && RESOLVE_INT.is_match(text) {
        return false;
    }
    if first == '<' && text == "<<" {
        return false; // merge
    }
    if "~nN".contains(first) && RESOLVE_NULL.is_match(text) {
        return false;
    }
    if "0123456789".contains(first) && RESOLVE_TIMESTAMP.is_match(text) {
        return false;
    }
    if first == '=' && text == "=" {
        return false; // value
    }
    true
}

//------------------------------------------------------------------
// 줄바꿈 글자인지 (PyYAML '\n\x85  ')
//------------------------------------------------------------------
fn is_break(ch: char) -> bool {
    matches!(ch, '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

//------------------------------------------------------------------
// 공백 · 줄바꿈 · 끝 (PyYAML '\0 \t\r\n\x85  ')
//------------------------------------------------------------------
fn is_blank_or_break(ch: char) -> bool {
    matches!(ch, '\0' | ' ' | '\t' | '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

//------------------------------------------------------------------
// PyYAML analyze_scalar 결과 중 쓰는 것만
//------------------------------------------------------------------
struct ScalarAnalysis {
    empty: bool,              // 빈 글
    multiline: bool,          // 줄바꿈이 있음
    allow_block_plain: bool,  // 따옴표 없이 써도 됨
    allow_single_quoted: bool, // '…' 로 써도 됨
}

//------------------------------------------------------------------
// 글 하나 분석 (PyYAML Emitter.analyze_scalar 를 그대로 옮김, allow_unicode=True)
// -in : scalar = '경조사지원규정'
// -out: ScalarAnalysis
//------------------------------------------------------------------
fn analyze_scalar(scalar: &str) -> ScalarAnalysis {
    let chars: Vec<char> = scalar.chars().collect();
    if chars.is_empty() {
        return ScalarAnalysis { empty: true, multiline: false, allow_block_plain: true, allow_single_quoted: true };
    }

    let mut block_indicators = false;
    let mut line_breaks = false;
    let mut special_characters = false;
    let mut leading_space = false;
    let mut leading_break = false;
    let mut trailing_space = false;
    let mut trailing_break = false;
    let mut break_space = false;
    let mut space_break = false;

    // '---' · '...' 로 시작하면 문서 구분자로 읽힘
    if scalar.starts_with("---") || scalar.starts_with("...") {
        block_indicators = true;
    }

    let mut preceded_by_whitespace = true;
    let mut followed_by_whitespace = chars.len() == 1 || is_blank_or_break(chars[1]);
    let mut previous_space = false;
    let mut previous_break = false;

    let length = chars.len();
    let mut index = 0;
    while index < length {
        let ch = chars[index];

        //==============================================================
        // 1) 표시 글자 (indicator) — 첫 글자 / 가운데 글자 규칙이 다름
        //==============================================================
        if index == 0 {
            if "#,[]{}&*!|>'\"%@`".contains(ch) {
                block_indicators = true;
            }
            if ch == '?' || ch == ':' {
                if followed_by_whitespace {
                    block_indicators = true;
                }
            }
            if ch == '-' && followed_by_whitespace {
                block_indicators = true;
            }
        } else {
            if ch == ':' && followed_by_whitespace {
                block_indicators = true;
            }
            if ch == '#' && preceded_by_whitespace {
                block_indicators = true;
            }
        }

        //==============================================================
        // 2) 줄바꿈 · 특수 글자
        //==============================================================
        if is_break(ch) {
            line_breaks = true;
        }
        let is_ascii_printable = ch == '\n' || ('\u{20}'..='\u{7e}').contains(&ch);
        if !is_ascii_printable {
            let is_unicode_printable = (ch == '\u{85}'
                || ('\u{a0}'..='\u{d7ff}').contains(&ch)
                || ('\u{e000}'..='\u{fffd}').contains(&ch)
                || ('\u{10000}'..'\u{10ffff}').contains(&ch))
                && ch != '\u{feff}';
            if !is_unicode_printable {
                special_characters = true; // 탭 · 제어 글자 등 → 큰따옴표
            }
        }

        //==============================================================
        // 3) 앞 · 뒤 공백, 공백과 줄바꿈의 이어짐
        //==============================================================
        if ch == ' ' {
            if index == 0 {
                leading_space = true;
            }
            if index == length - 1 {
                trailing_space = true;
            }
            if previous_break {
                break_space = true;
            }
            previous_space = true;
            previous_break = false;
        } else if is_break(ch) {
            if index == 0 {
                leading_break = true;
            }
            if index == length - 1 {
                trailing_break = true;
            }
            if previous_space {
                space_break = true;
            }
            previous_space = false;
            previous_break = true;
        } else {
            previous_space = false;
            previous_break = false;
        }

        index += 1;
        preceded_by_whitespace = is_blank_or_break(ch);
        followed_by_whitespace = index + 1 >= length || is_blank_or_break(chars[index + 1]);
    }

    //==============================================================
    // 4) 쓸 수 있는 꼴 정하기
    //==============================================================
    let mut allow_block_plain = true;
    let mut allow_single_quoted = true;
    if leading_space || leading_break || trailing_space || trailing_break {
        allow_block_plain = false;
    }
    if break_space {
        allow_block_plain = false;
        allow_single_quoted = false;
    }
    if space_break || special_characters {
        allow_block_plain = false;
        allow_single_quoted = false;
    }
    if line_breaks {
        allow_block_plain = false;
    }
    if block_indicators {
        allow_block_plain = false;
    }
    ScalarAnalysis { empty: false, multiline: line_breaks, allow_block_plain, allow_single_quoted }
}

//------------------------------------------------------------------
// 따옴표 꼴 고르기 (PyYAML choose_scalar_style, 블록 문맥)
// -in : text = 글, simple_key = 매핑의 키인지
// -out: char = ' '(plain) | '\'' | '"'
//------------------------------------------------------------------
fn choose_style(text: &str, simple_key: bool) -> char {
    let analysis = analyze_scalar(text);
    let implicit_str = resolves_to_str(text);
    if implicit_str {
        let key_blocked = simple_key && (analysis.empty || analysis.multiline);
        if !key_blocked && analysis.allow_block_plain {
            return ' ';
        }
    }
    if analysis.allow_single_quoted && !(simple_key && analysis.multiline) {
        return '\'';
    }
    '"'
}

//------------------------------------------------------------------
// 작은따옴표 글 쓰기 (PyYAML write_single_quoted, 폭 제한 없음)
// => 글 안의 ' 는 '' 로, 줄바꿈은 빈 줄을 하나 더 넣고 들여쓰기
// -in : text = 글, indent = 이어지는 줄의 들여쓰기
//------------------------------------------------------------------
fn write_single_quoted(out: &mut String, text: &str, indent: usize) {
    out.push('\'');
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        //-------------------------------------------------------------------
        if is_break(ch) {
            // 줄바꿈 덩어리 — 첫 글자가 '\n' 이면 빈 줄 하나 더 (PyYAML 동작)
            let start = index;
            while index < chars.len() && is_break(chars[index]) {
                index += 1;
            }
            if chars[start] == '\n' {
                out.push('\n');
            }
            for break_char in &chars[start..index] {
                if *break_char == '\n' {
                    out.push('\n');
                } else {
                    out.push(*break_char);
                }
            }
            for _ in 0..indent {
                out.push(' '); // 다음 줄 들여쓰기
            }
            continue;
        }
        //-------------------------------------------------------------------
        if ch == '\'' {
            out.push_str("''"); // 작은따옴표는 두 번
        } else {
            out.push(ch);
        }
        index += 1;
    }
    out.push('\'');
}

//------------------------------------------------------------------
// 큰따옴표 글 쓰기 (PyYAML write_double_quoted, allow_unicode=True, 폭 제한 없음)
// => 인쇄할 수 없는 글자는 \t · \n · \xXX · \uXXXX · \UXXXXXXXX 로
//------------------------------------------------------------------
fn write_double_quoted(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        let printable = ('\u{20}'..='\u{7e}').contains(&ch)
            || ('\u{a0}'..='\u{d7ff}').contains(&ch)
            || ('\u{e000}'..='\u{fffd}').contains(&ch);
        let must_escape = matches!(ch, '"' | '\\' | '\u{85}' | '\u{2028}' | '\u{2029}' | '\u{feff}') || !printable;
        if !must_escape {
            out.push(ch);
            continue;
        }
        // PyYAML ESCAPE_REPLACEMENTS
        let replacement = match ch {
            '\0' => Some("0"),
            '\u{07}' => Some("a"),
            '\u{08}' => Some("b"),
            '\t' => Some("t"),
            '\n' => Some("n"),
            '\u{0b}' => Some("v"),
            '\u{0c}' => Some("f"),
            '\r' => Some("r"),
            '\u{1b}' => Some("e"),
            '"' => Some("\""),
            '\\' => Some("\\"),
            '\u{85}' => Some("N"),
            '\u{a0}' => Some("_"),
            '\u{2028}' => Some("L"),
            '\u{2029}' => Some("P"),
            _ => None,
        };
        out.push('\\');
        match replacement {
            Some(code) => out.push_str(code),
            None => {
                let code_point = ch as u32;
                if code_point <= 0xff {
                    out.push_str(&format!("x{:02X}", code_point));
                } else if code_point <= 0xffff {
                    out.push_str(&format!("u{:04X}", code_point));
                } else {
                    out.push_str(&format!("U{:08X}", code_point));
                }
            }
        }
    }
    out.push('"');
}

//------------------------------------------------------------------
// 글 값 하나 쓰기 (꼴을 골라서)
// -in : text, simple_key = 키인지, indent = 여러 줄일 때 이어지는 줄 들여쓰기
//------------------------------------------------------------------
fn write_string(out: &mut String, text: &str, simple_key: bool, indent: usize) {
    match choose_style(text, simple_key) {
        ' ' => out.push_str(text),
        '\'' => write_single_quoted(out, text, indent),
        _ => write_double_quoted(out, text),
    }
}

//------------------------------------------------------------------
// 글이 아닌 값 (숫자 · 불 · null) 글로
//------------------------------------------------------------------
fn scalar_text(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(flag) => {
            if *flag {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

//------------------------------------------------------------------
// 값이 스칼라(한 줄에 바로 쓰는 값)인지 — 빈 목록 · 빈 매핑도 '[]' · '{}' 로 한 줄
//------------------------------------------------------------------
fn is_inline(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => true,
    }
}

//------------------------------------------------------------------
// 한 줄 값 쓰기
//------------------------------------------------------------------
fn write_inline(out: &mut String, value: &Value, indent: usize) {
    match value {
        Value::String(text) => write_string(out, text, false, indent),
        Value::Array(_) => out.push_str("[]"),
        Value::Object(_) => out.push_str("{}"),
        _ => out.push_str(&scalar_text(value)),
    }
}

//------------------------------------------------------------------
// 매핑 쓰기 (블록 꼴)
// -in : map = 앞머리, indent = 키 들여쓰기, first_inline = 첫 키를 '- ' 뒤에 바로 쓰는지 (목록 항목 안)
//------------------------------------------------------------------
fn write_mapping(out: &mut String, map: &Map<String, Value>, indent: usize, first_inline: bool) {
    let mut is_first = true;
    for (key, value) in map {
        // 키 앞 들여쓰기 (목록 항목의 첫 키는 '- ' 바로 뒤)
        if !(is_first && first_inline) {
            for _ in 0..indent {
                out.push(' ');
            }
        }
        is_first = false;
        write_string(out, key, true, indent);
        out.push(':');

        //-------------------------------------------------------------------
        if is_inline(value) {
            // 스칼라 값 → 같은 줄
            out.push(' ');
            write_inline(out, value, indent + 2); // 여러 줄 글의 이어지는 줄은 키보다 2칸 더 (PyYAML)
            out.push('\n');
        }
        //-------------------------------------------------------------------
        else if let Value::Object(child) = value {
            // 하위 매핑 → 다음 줄, 2칸 더
            out.push('\n');
            write_mapping(out, child, indent + 2, false);
        }
        //-------------------------------------------------------------------
        else if let Value::Array(items) = value {
            // 목록 → 다음 줄, 키와 같은 들여쓰기 (PyYAML 의 indentless 목록)
            out.push('\n');
            write_sequence(out, items, indent);
        }
    }
}

//------------------------------------------------------------------
// 목록 쓰기 (블록 꼴) — 항목마다 '- '
// -in : items, indent = '-' 앞 들여쓰기
//------------------------------------------------------------------
fn write_sequence(out: &mut String, items: &[Value], indent: usize) {
    for item in items {
        for _ in 0..indent {
            out.push(' ');
        }
        out.push_str("- ");
        //-------------------------------------------------------------------
        if is_inline(item) {
            write_inline(out, item, indent + 2);
            out.push('\n');
        }
        //-------------------------------------------------------------------
        else if let Value::Object(child) = item {
            // 매핑 항목 — 첫 키는 '- ' 뒤, 나머지 키는 2칸 더
            write_mapping(out, child, indent + 2, true);
        }
        //-------------------------------------------------------------------
        else if let Value::Array(child_items) = item {
            // 목록 안 목록 — 첫 항목은 '- ' 뒤 (드묾)
            let mut nested = String::new();
            write_sequence(&mut nested, child_items, indent + 2);
            out.push_str(nested.trim_start_matches(' '));
        }
    }
}

//------------------------------------------------------------------
// 앞머리 매핑을 YAML 글로 (PyYAML safe_dump 와 같은 꼴)
// -in : map = {"type": "Article", "title": "…", …}
// -out: String = 'type: Article\ntitle: …\n' (빈 매핑이면 '{}\n')
//------------------------------------------------------------------
pub fn dump_yaml(map: &Map<String, Value>) -> String {
    let mut out = String::new();
    if map.is_empty() {
        return "{}\n".to_string();
    }
    write_mapping(&mut out, map, 0, false);
    out
}

//------------------------------------------------------------------
// yaml-rust2 값을 serde_json 값으로 (날짜는 글 그대로 — Python normalize_yaml_values 와 같은 결과)
//------------------------------------------------------------------
fn yaml_to_json(value: &Yaml) -> Value {
    match value {
        Yaml::Real(text) => {
            // 숫자로 읽을 수 있으면 숫자, 아니면 글
            match text.parse::<f64>() {
                Ok(number) => match serde_json::Number::from_f64(number) {
                    Some(json_number) => Value::Number(json_number),
                    None => Value::String(text.clone()),
                },
                Err(_) => Value::String(text.clone()),
            }
        }
        Yaml::Integer(number) => Value::Number((*number).into()),
        Yaml::String(text) => Value::String(text.clone()),
        Yaml::Boolean(flag) => Value::Bool(*flag),
        Yaml::Array(items) => {
            let mut converted: Vec<Value> = Vec::new();
            for item in items {
                converted.push(yaml_to_json(item));
            }
            Value::Array(converted)
        }
        Yaml::Hash(hash) => {
            let mut converted = Map::new();
            for (key, item) in hash {
                let key_text = match key {
                    Yaml::String(text) => text.clone(),
                    Yaml::Integer(number) => number.to_string(),
                    Yaml::Real(text) => text.clone(),
                    Yaml::Boolean(flag) => flag.to_string(),
                    _ => String::new(),
                };
                converted.insert(key_text, yaml_to_json(item));
            }
            Value::Object(converted)
        }
        Yaml::Null => Value::Null,
        _ => Value::Null,
    }
}

//------------------------------------------------------------------
// YAML 글을 매핑으로 읽기
// -in : text = 'type: Article\ntitle: 경조사 휴가\n'
// -out: Ok(Some(map)) = 매핑, Ok(None) = 매핑이 아님, Err(오류 글) = YAML 문법 오류
//------------------------------------------------------------------
// [bong][2026-12-10] 따옴표 없는 날짜 · 시각 글이 실제 날짜인지 (PyYAML 은 timestamp 로 읽어 날짜가 아니면 오류)
// -in : text = 'at: 2026-13-45'
// -out: Ok(()) | Err('yaml:timestamp …')
//------------------------------------------------------------------
fn check_plain_timestamps(text: &str) -> Result<(), String> {
    use yaml_rust2::parser::{Event, Parser};
    use yaml_rust2::scanner::TScalarStyle;
    let mut parser = Parser::new_from_str(text);
    loop {
        let (event, _) = match parser.next_token() {
            Ok(item) => item,
            Err(_) => return Ok(()), // 문법 오류는 아래 로더가 알림
        };
        match event {
            Event::StreamEnd => return Ok(()),
            Event::Scalar(value, TScalarStyle::Plain, _, None) => {
                if RESOLVE_TIMESTAMP.is_match(&value) && !is_real_timestamp(&value) {
                    return Err(format!("yaml:timestamp 값이 날짜가 아님: {}", value));
                }
            }
            _ => {}
        }
    }
}

//------------------------------------------------------------------
// 날짜 부분(연-월-일)과 시각 부분(시:분:초)이 실제 값인지
//------------------------------------------------------------------
fn is_real_timestamp(value: &str) -> bool {
    let digits: Vec<u32> = value
        .split(|ch: char| !ch.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .take(6)
        .map(|part| part.parse::<u32>().unwrap_or(9999))
        .collect();
    if digits.len() < 3 {
        return false;
    }
    let date_ok = chrono::NaiveDate::from_ymd_opt(digits[0] as i32, digits[1], digits[2]).is_some();
    if !date_ok {
        return false;
    }
    if digits.len() >= 6 {
        return chrono::NaiveTime::from_hms_opt(digits[3], digits[4], digits[5]).is_some();
    }
    true
}

//------------------------------------------------------------------
pub fn load_yaml_mapping(text: &str) -> Result<Option<Map<String, Value>>, String> {
    // [bong][2026-12-10] PyYAML 은 따옴표 없는 엉터리 날짜('2026-13-45')를 읽다가 오류를 낸다 → 같게
    check_plain_timestamps(text)?;
    let documents = match YamlLoader::load_from_str(text) {
        Ok(documents) => documents,
        Err(error) => return Err(format!("yaml:{}", error)),
    };
    // 빈 앞머리는 빈 매핑 (§11 : 없음 · 빈 값 · null 은 같게)
    if documents.is_empty() {
        return Ok(Some(Map::new()));
    }
    match yaml_to_json(&documents[0]) {
        Value::Object(map) => Ok(Some(map)),
        Value::Null => Ok(Some(Map::new())),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn quoting_rules() {
        // 기대 값 = PyYAML 6 safe_dump(sort_keys=False, allow_unicode=True, width=100000) 실제 출력
        let meta = json!({"okf_version": "0.3", "title": "사내 규정", "at": "2026-12-09T10:00:00+09:00",
            "date": "2026-12-09", "empty": "", "yes": "yes", "colon": "a: b", "hash": "a #b", "lead": "- x",
            "quote": "it's", "tab": "a\tb", "num": 3, "list": ["a", "b"], "nested": {"pages": [3, 4]}, "none": [],
            "objs": [{"id": "s1", "resource": "/x.md"}], "ml": "a\nb", "ml2": "첫 줄\n\n셋째", "lead_sp": " x",
            "q": "\"a\"", "st": "*x", "pct": "%x", "bt": "`x", "ex": "!x", "gt": "> x", "amp": "&a", "brk": "[a]",
            "qm": "? x", "qm2": "?x", "dash": "-x", "dot3": "...x", "emoji": "😀", "emoji_tab": "😀\t", "x": "1:20",
            "n": "null", "tilde": "~", "e": "1e3", "u": "\u{2028}", "nb": "a\u{a0}b", "zw": "\u{feff}a", "cm": "a,b",
            "col2": "a:b", "hash2": "a#b", "sp_end": "a ", "nested2": {"a": {"b": [{"c": 1, "d": [1, 2]}]}}});
        let text = dump_yaml(meta.as_object().unwrap());
        let expected = "okf_version: '0.3'\ntitle: 사내 규정\nat: '2026-12-09T10:00:00+09:00'\ndate: '2026-12-09'\nempty: ''\n'yes': 'yes'\ncolon: 'a: b'\nhash: 'a #b'\nlead: '- x'\nquote: it's\ntab: \"a\\tb\"\nnum: 3\nlist:\n- a\n- b\nnested:\n  pages:\n  - 3\n  - 4\nnone: []\nobjs:\n- id: s1\n  resource: /x.md\nml: 'a\n\n  b'\nml2: '첫 줄\n\n\n  셋째'\nlead_sp: ' x'\nq: '\"a\"'\nst: '*x'\npct: '%x'\nbt: '`x'\nex: '!x'\ngt: '> x'\namp: '&a'\nbrk: '[a]'\nqm: '? x'\nqm2: ?x\ndash: -x\ndot3: '...x'\nemoji: 😀\nemoji_tab: \"\\U0001F600\\t\"\nx: '1:20'\nn: 'null'\ntilde: '~'\ne: 1e3\nu: '\u{2028}  '\nnb: a\u{a0}b\nzw: \"\\uFEFFa\"\ncm: a,b\ncol2: a:b\nhash2: a#b\nsp_end: 'a '\nnested2:\n  a:\n    b:\n    - c: 1\n      d:\n      - 1\n      - 2\n";
        assert_eq!(text, expected);
    }
}
