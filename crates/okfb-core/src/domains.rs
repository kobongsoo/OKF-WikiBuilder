//----------------------------------------------------------------------
// 주제(domain) 목록 — 번들마다 따로 (설계서 4.11)
// - 옵션 bundle.domains = 목록 파일 경로(글) 또는 JSON 배열(['복리후생', {"name": "인사", "hint": "…"}])
// - 비어 있으면 주제 판정을 하지 않는다 (계획 프롬프트에서도 주제 항목을 뺌)
// - 주제는 경로(id)에 쓰지 않는다 → 목록 · 판정이 바뀌어도 문서 id 는 그대로
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let domains = load_domains(&options.bundle.domains)?;          // Option<DomainList>
// let name = domains.as_ref().map(|list| list.resolve("복리후생"));
//--------------------------------------------------------------------------------

use serde_json::Value;
use std::path::Path;

use crate::options::{DomainItem, DomainList};
use crate::text::sha256_hex;
use crate::yaml::load_yaml_mapping;

//------------------------------------------------------------------
// 주제 목록 읽기
// -in : value = 옵션 bundle.domains
// -out: Ok(None) = 주제 판정 안 함 | Ok(Some(목록))
//------------------------------------------------------------------
pub fn load_domains(value: &Value) -> Result<Option<DomainList>, String> {
    let mut list: DomainList = match value {
        //-------------------------------------------------------------------
        Value::Null => return Ok(None),
        //-------------------------------------------------------------------
        Value::String(path) if path.trim().is_empty() => return Ok(None),
        //-------------------------------------------------------------------
        Value::String(path) => {
            // 목록 파일 (YAML)
            let text = std::fs::read_to_string(path).map_err(|error| format!("주제 목록을 읽을 수 없음 {}: {}", path, error))?;
            let map = match load_yaml_mapping(&text) {
                Ok(Some(map)) => map,
                Ok(None) => return Err(format!("주제 목록이 YAML 매핑이 아님: {}", path)),
                Err(error) => return Err(format!("주제 목록 YAML 오류 {}: {}", path, error)),
            };
            let mut parsed: DomainList =
                serde_json::from_value(Value::Object(map)).map_err(|error| format!("주제 목록 모양 오류 {}: {}", path, error))?;
            parsed.name = Path::new(path).file_stem().map(|stem| stem.to_string_lossy().to_string()).unwrap_or_default();
            parsed
        }
        //-------------------------------------------------------------------
        Value::Array(items) => {
            // JSON 배열 — 글이면 이름만, 객체면 name · hint
            let mut domains: Vec<DomainItem> = Vec::new();
            for item in items {
                match item {
                    Value::String(name) => domains.push(DomainItem { name: name.clone(), hint: String::new(), renamed_from: String::new() }),
                    Value::Object(_) => {
                        let parsed: DomainItem = serde_json::from_value(item.clone()).map_err(|error| format!("주제 항목 오류: {}", error))?;
                        domains.push(parsed);
                    }
                    _ => return Err("주제 항목은 글 또는 {name, hint} 이어야 함".to_string()),
                }
            }
            DomainList { domains, fallback: "기타".to_string(), multi: false, topic_index: false, name: "inline".to_string() }
        }
        //-------------------------------------------------------------------
        Value::Object(_) => {
            let mut parsed: DomainList = serde_json::from_value(value.clone()).map_err(|error| format!("주제 목록 오류: {}", error))?;
            parsed.name = "inline".to_string();
            parsed
        }
        //-------------------------------------------------------------------
        _ => return Err("bundle.domains 는 파일 경로 · 배열 · 객체여야 함".to_string()),
    };
    if list.domains.is_empty() {
        return Ok(None);
    }
    if list.fallback.trim().is_empty() {
        list.fallback = "기타".to_string();
    }
    Ok(Some(list))
}

impl DomainList {
    //------------------------------------------------------------------
    // 고를 수 있는 이름 전부 (목록 + fallback)
    //------------------------------------------------------------------
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.domains.iter().map(|item| item.name.clone()).collect();
        if !names.contains(&self.fallback) {
            names.push(self.fallback.clone());
        }
        names
    }

    //------------------------------------------------------------------
    // 목록 지문 ('company@1a2b3c4d') — 잠금 파일에 남겨 목록이 바뀌었는지 봄
    //------------------------------------------------------------------
    pub fn fingerprint(&self) -> String {
        let joined = self.names().join("\n");
        format!("{}@{}", self.name, &sha256_hex(joined.as_bytes())[..8])
    }

    //------------------------------------------------------------------
    // 이름이 목록에 있는지 (renamed_from 으로 바뀐 옛 이름이면 새 이름으로)
    // -out: Some(목록 안 이름) | None (목록에서 빠짐)
    //------------------------------------------------------------------
    pub fn resolve(&self, name: &str) -> Option<String> {
        let trimmed = name.trim();
        if self.names().iter().any(|known| known == trimmed) {
            return Some(trimmed.to_string());
        }
        for item in &self.domains {
            if !item.renamed_from.is_empty() && item.renamed_from == trimmed {
                return Some(item.name.clone());
            }
        }
        None
    }

    //------------------------------------------------------------------
    // 계획 프롬프트에 넣는 목록 글
    //------------------------------------------------------------------
    pub fn prompt_lines(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        for item in &self.domains {
            if item.hint.is_empty() {
                lines.push(format!("- {}", item.name));
            } else {
                lines.push(format!("- {} : {}", item.name, item.hint));
            }
        }
        lines.push(format!("- {} : 위 어느 것에도 맞지 않을 때", self.fallback));
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn inline_list() {
        let list = load_domains(&json!(["복리후생", {"name": "인사", "hint": "휴가", "renamed_from": "인사 · 근태"}])).unwrap().unwrap();
        assert_eq!(list.names(), vec!["복리후생", "인사", "기타"]);
        assert_eq!(list.resolve("인사 · 근태"), Some("인사".to_string()));
        assert_eq!(list.resolve("없음"), None);
        assert!(load_domains(&json!(null)).unwrap().is_none());
    }
}
