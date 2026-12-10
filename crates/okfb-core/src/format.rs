//----------------------------------------------------------------------
// OKF 형식 프로필 + 판별 어댑터 (설계서 4.10)
// - 내부 모델은 판과 상관없이 v0.3 이름으로 키를 갖는다 (type · title · sources · generated …)
// - 파일로 쓸 때 프로필의 keys 표로 이름을 바꾸고, 읽을 때 거꾸로 바꾼다
//   => 새 판이 키 이름 · 값 목록만 바꾸면 프로필 YAML 만 넣으면 된다
// - 프로필로 적을 수 없는 동작(링크 기준 · index.md 꼴)은 adapter 이름으로 고른다 (지금은 v0_3 하나)
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let profile = FormatProfile::load(Some("0.3"), None)?;     // DLL 에 박힌 0.3
// let external = profile.to_external(&meta);                // 파일에 쓸 앞머리
//--------------------------------------------------------------------------------

use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

use crate::yaml::load_yaml_mapping;

//----------------------------------------------------------------------
// 전역 상수 — DLL 에 박힌 형식 프로필들
//----------------------------------------------------------------------
pub const BUILTIN_FORMATS: &[(&str, &str)] = &[("0.3", include_str!("../../../formats/okf-0.3.yaml"))];
pub const KNOWN_ADAPTERS: &[&str] = &["v0_3"]; // 이 DLL 이 아는 판별 어댑터

//----------------------------------------------------------------------
// 프로필 YAML 의 모양
//----------------------------------------------------------------------
#[derive(Debug, Clone, Deserialize)]
pub struct ConceptRules {
    #[serde(default)]
    pub required: Vec<String>, // 필수 키 (내부 이름)
    #[serde(default)]
    pub recommended: Vec<String>, // 권장 키
    #[serde(default)]
    pub keys: BTreeMap<String, String>, // 내부 이름 → 판의 키 이름
    #[serde(default)]
    pub trust_keys: BTreeMap<String, String>, // generated · verified 안의 by · at
    #[serde(default)]
    pub source_keys: BTreeMap<String, String>, // sources 항목 안의 키
    #[serde(default)]
    pub source_required: Vec<String>,
    #[serde(default)]
    pub status_values: Vec<String>, // status 로 쓸 수 있는 값
    #[serde(default)]
    pub status_default: String, // status 가 없을 때의 값
    #[serde(default)]
    pub actor_prefixes: Vec<String>,
    #[serde(default)]
    pub extension_prefix: String,
    #[serde(default)]
    pub timestamp_keys: Vec<String>,
    #[serde(default)]
    pub path_keys: Vec<String>, // 값이 번들 안 경로인 키 (링크 검사)
}

#[derive(Debug, Clone, Deserialize)]
pub struct LinkRules {
    pub root_prefix: String,   // '/' 로 시작하면 번들 루트 기준
    pub relative_base: String, // 'file_dir' (v0.3) | 'root' (v0.2 이하)
    #[serde(default)]
    pub typed_relations: bool, // 링크에 관계 종류를 쓸 수 있는 판인지
}

#[derive(Debug, Clone, Deserialize)]
pub struct IndexRules {
    pub name: String,
    #[serde(default)]
    pub bundle_keys: Vec<String>, // 루트 index.md 앞머리 키
}

#[derive(Debug, Clone, Deserialize)]
pub struct LogRules {
    pub name: String,
    #[serde(default)]
    pub title: String, // 처음 만들 때 맨 위 제목
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReservedFiles {
    pub index: IndexRules,
    pub log: LogRules,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FormatProfile {
    pub okf_version: String, // '0.3'
    pub adapter: String,     // 'v0_3'
    #[serde(default)]
    pub spec: String,
    pub concept: ConceptRules,
    pub links: LinkRules,
    pub reserved_files: ReservedFiles,
}

impl FormatProfile {
    //------------------------------------------------------------------
    // 프로필 읽기
    // -option : okf_version = '0.3' (default=None → 박힌 것 중 가장 높은 판)
    // -option : profile_text = 바깥 프로필 YAML 글 (주면 이것을 씀)
    // -out: Ok(FormatProfile) | Err(오류 글)
    //------------------------------------------------------------------
    pub fn load(okf_version: Option<&str>, profile_text: Option<&str>) -> Result<FormatProfile, String> {
        // 1) 글 고르기 — 바깥 프로필이 먼저
        let text: String = match profile_text {
            Some(text) => text.to_string(),
            None => {
                let wanted = okf_version.unwrap_or("0.3");
                let mut found: Option<&str> = None;
                for (version, builtin_text) in BUILTIN_FORMATS {
                    if *version == wanted {
                        found = Some(builtin_text);
                    }
                }
                match found {
                    Some(builtin_text) => builtin_text.to_string(),
                    None => {
                        return Err(format!(
                            "OKF {} 형식 프로필이 이 DLL 에 없음 — format.profile 로 프로필 파일을 주거나 새 판 okf_builder 필요",
                            wanted
                        ))
                    }
                }
            }
        };

        // 2) YAML → 구조체
        let map = match load_yaml_mapping(&text) {
            Ok(Some(map)) => map,
            Ok(None) => return Err("형식 프로필이 YAML 매핑이 아님".to_string()),
            Err(error) => return Err(format!("형식 프로필 YAML 오류: {}", error)),
        };
        let profile: FormatProfile = match serde_json::from_value(Value::Object(map)) {
            Ok(profile) => profile,
            Err(error) => return Err(format!("형식 프로필 모양 오류: {}", error)),
        };

        // 3) 판과 어댑터 확인 — 모르는 어댑터를 옛 규칙으로 몰래 쓰지 않음
        if let Some(wanted) = okf_version {
            if profile_text.is_some() && profile.okf_version != wanted {
                return Err(format!("형식 프로필 판 {} 이 요청한 판 {} 과 다름", profile.okf_version, wanted));
            }
        }
        if !KNOWN_ADAPTERS.contains(&profile.adapter.as_str()) {
            return Err(format!(
                "형식 프로필의 adapter '{}' 를 이 DLL 이 모름 — 이 판을 쓰려면 새 판 okf_builder 필요",
                profile.adapter
            ));
        }
        Ok(profile)
    }

    //------------------------------------------------------------------
    // 내부 키 이름 → 판의 키 이름
    //------------------------------------------------------------------
    pub fn key(&self, internal: &str) -> String {
        match self.concept.keys.get(internal) {
            Some(name) => name.clone(),
            None => internal.to_string(),
        }
    }

    //------------------------------------------------------------------
    // 매핑 안 키 이름 바꾸기 (표에 있는 것만)
    //------------------------------------------------------------------
    fn rename_map(map: &Map<String, Value>, table: &BTreeMap<String, String>, reverse: bool) -> Map<String, Value> {
        let mut renamed = Map::new();
        for (key, value) in map {
            let mut new_key = key.clone();
            for (internal, external) in table {
                if !reverse && key == internal {
                    new_key = external.clone();
                }
                if reverse && key == external {
                    new_key = internal.clone();
                }
            }
            renamed.insert(new_key, value.clone());
        }
        renamed
    }

    //------------------------------------------------------------------
    // 앞머리 키 바꾸기 (최상위 · generated · verified · sources 항목)
    // -in : meta = 앞머리, reverse = true 면 판 이름 → 내부 이름
    //------------------------------------------------------------------
    fn convert(&self, meta: &Map<String, Value>, reverse: bool) -> Map<String, Value> {
        let top = Self::rename_map(meta, &self.concept.keys, reverse);
        let mut converted = Map::new();
        for (key, value) in top {
            // 이 키의 내부 이름 (reverse 면 이미 내부 이름)
            let internal_name = if reverse { key.clone() } else { self.internal_of(&key) };
            let new_value = match (internal_name.as_str(), &value) {
                ("generated", Value::Object(child)) => {
                    Value::Object(Self::rename_map(child, &self.concept.trust_keys, reverse))
                }
                ("verified", Value::Array(items)) => {
                    let mut list: Vec<Value> = Vec::new();
                    for item in items {
                        match item {
                            Value::Object(child) => {
                                list.push(Value::Object(Self::rename_map(child, &self.concept.trust_keys, reverse)))
                            }
                            other => list.push(other.clone()),
                        }
                    }
                    Value::Array(list)
                }
                ("sources", Value::Array(items)) => {
                    let mut list: Vec<Value> = Vec::new();
                    for item in items {
                        match item {
                            Value::Object(child) => {
                                list.push(Value::Object(Self::rename_map(child, &self.concept.source_keys, reverse)))
                            }
                            other => list.push(other.clone()),
                        }
                    }
                    Value::Array(list)
                }
                _ => value.clone(),
            };
            converted.insert(key, new_value);
        }
        converted
    }

    //------------------------------------------------------------------
    // 판의 키 이름 → 내부 이름
    //------------------------------------------------------------------
    fn internal_of(&self, external: &str) -> String {
        for (internal, name) in &self.concept.keys {
            if name == external {
                return internal.clone();
            }
        }
        external.to_string()
    }

    //------------------------------------------------------------------
    // 내부 앞머리 → 파일에 쓸 앞머리
    //------------------------------------------------------------------
    pub fn to_external(&self, meta: &Map<String, Value>) -> Map<String, Value> {
        self.convert(meta, false)
    }

    //------------------------------------------------------------------
    // 파일에서 읽은 앞머리 → 내부 앞머리
    //------------------------------------------------------------------
    pub fn to_internal(&self, meta: &Map<String, Value>) -> Map<String, Value> {
        let mut renamed = Self::rename_map(meta, &self.concept.keys, true);
        // 하위 키는 내부 이름 기준으로 다시
        let mut converted = Map::new();
        for (key, value) in renamed.iter_mut() {
            converted.insert(key.clone(), value.clone());
        }
        self.convert_children_reverse(converted)
    }

    //------------------------------------------------------------------
    // 하위 키(generated · verified · sources) 이름을 내부 이름으로
    //------------------------------------------------------------------
    fn convert_children_reverse(&self, meta: Map<String, Value>) -> Map<String, Value> {
        let mut converted = Map::new();
        for (key, value) in meta {
            let new_value = match (key.as_str(), &value) {
                ("generated", Value::Object(child)) => {
                    Value::Object(Self::rename_map(child, &self.concept.trust_keys, true))
                }
                ("verified", Value::Array(items)) | ("sources", Value::Array(items)) => {
                    let table = if key == "verified" { &self.concept.trust_keys } else { &self.concept.source_keys };
                    let mut list: Vec<Value> = Vec::new();
                    for item in items {
                        match item {
                            Value::Object(child) => list.push(Value::Object(Self::rename_map(child, table, true))),
                            other => list.push(other.clone()),
                        }
                    }
                    Value::Array(list)
                }
                ("verified", Value::Object(child)) => {
                    Value::Object(Self::rename_map(child, &self.concept.trust_keys, true))
                }
                _ => value.clone(),
            };
            converted.insert(key, new_value);
        }
        converted
    }

    //------------------------------------------------------------------
    // 이 판의 status 기본값
    //------------------------------------------------------------------
    pub fn status_default(&self) -> String {
        if self.concept.status_default.is_empty() {
            return "stable".to_string();
        }
        self.concept.status_default.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn builtin_03_identity() {
        let profile = FormatProfile::load(Some("0.3"), None).unwrap();
        let meta = json!({"type": "Article", "generated": {"by": "process:x", "at": "2026-12-10"}}).as_object().unwrap().clone();
        assert_eq!(profile.to_external(&meta), meta);
    }

    #[test]
    fn renamed_profile_roundtrip() {
        // 키 이름만 바꾼 가짜 0.4 — generated → provenance, by → actor
        let text = include_str!("../../../formats/okf-0.3.yaml")
            .replace("okf_version: \"0.3\"", "okf_version: \"0.4\"")
            .replace("generated: \"generated\"", "generated: \"provenance\"")
            .replace("trust_keys: {by: \"by\", at: \"at\"}", "trust_keys: {by: \"actor\", at: \"at\"}");
        let profile = FormatProfile::load(Some("0.4"), Some(&text)).unwrap();
        let meta = json!({"type": "Article", "generated": {"by": "process:x", "at": "2026-12-10"}}).as_object().unwrap().clone();
        let external = profile.to_external(&meta);
        assert_eq!(Value::Object(external.clone()), json!({"type": "Article", "provenance": {"actor": "process:x", "at": "2026-12-10"}}));
        assert_eq!(profile.to_internal(&external), meta);
    }

    #[test]
    fn unknown_version_refused() {
        assert!(FormatProfile::load(Some("0.9"), None).is_err());
    }
}
