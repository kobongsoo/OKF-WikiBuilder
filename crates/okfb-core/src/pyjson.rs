//----------------------------------------------------------------------
// Python json.dumps(value, ensure_ascii=False) 와 같은 글 만들기
// - 캐시 키(sha256)를 Python 기준 구현과 같게 만들려고 쓴다 → Python 이 만든 LLM 캐시를 그대로 다시 쓸 수 있다
// - 구분자는 Python 기본값 ', ' 과 ': ' (serde_json 의 압축 꼴과 다름)
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let text = okfb_core::pyjson::dumps(&serde_json::json!({"v": "c1", "articles": [["A1", "제목", "본문"]]}));
// // '{"v": "c1", "articles": [["A1", "제목", "본문"]]}'
//--------------------------------------------------------------------------------

use serde_json::Value;

//------------------------------------------------------------------
// 글 하나를 JSON 글로 (Python ESCAPE : \x00-\x1f · \\ · " 만 바꿈, 한글 그대로)
// -in : text = '줄\n바꿈'
// -out: String = '"줄\\n바꿈"'
//------------------------------------------------------------------
fn dump_string(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            _ => {
                if (ch as u32) < 0x20 {
                    out.push_str(&format!("\\u{:04x}", ch as u32)); // 그 밖의 제어 글자
                } else {
                    out.push(ch);
                }
            }
        }
    }
    out.push('"');
}

//------------------------------------------------------------------
// 값 하나 (재귀)
//------------------------------------------------------------------
fn dump_value(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => dump_string(out, text),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(", "); // Python 기본 항목 구분자
                }
                dump_value(out, item);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                dump_string(out, key);
                out.push_str(": "); // Python 기본 키 구분자
                dump_value(out, item);
            }
            out.push('}');
        }
    }
}

//------------------------------------------------------------------
// Python json.dumps(value, ensure_ascii=False) 와 같은 글
// -in : value = serde_json::Value (키 순서는 넣은 순서 — preserve_order)
// -out: String
//------------------------------------------------------------------
pub fn dumps(value: &Value) -> String {
    let mut out = String::new();
    dump_value(&mut out, value);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn same_as_python() {
        // Python : json.dumps({"v": "c1", "a": [["A1", "줄\n\"q\"\t"]], "n": 3}, ensure_ascii=False)
        let value = json!({"v": "c1", "a": [["A1", "줄\n\"q\"\t"]], "n": 3});
        assert_eq!(dumps(&value), "{\"v\": \"c1\", \"a\": [[\"A1\", \"줄\\n\\\"q\\\"\\t\"]], \"n\": 3}");
    }
}
