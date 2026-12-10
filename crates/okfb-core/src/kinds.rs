//----------------------------------------------------------------------
// 문서 종류 표 (설계서 4.1) — 종류마다 폴더 · 문서 type · 단위 type · 쓸 수 있는 절 표시 · 요약 개념 type
// - 기본 = kinds/default.yaml (종류별 폴더), Python 기준 비교용 = kinds/company-v1.yaml (2폴더)
// - 옵션 "kinds" 에 'default' | 'company-v1' | YAML 파일 경로를 준다
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let kinds = KindTable::load("company-v1")?;
// let spec = kinds.spec("casebook");          // folder = "manuals"
//--------------------------------------------------------------------------------

use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

use crate::yaml::load_yaml_mapping;

//----------------------------------------------------------------------
// 전역 상수 — DLL 에 박힌 종류 표
//----------------------------------------------------------------------
const BUILTIN_KINDS: &[(&str, &str)] = &[
    ("default", include_str!("../../../kinds/default.yaml")),
    ("company-v1", include_str!("../../../kinds/company-v1.yaml")),
];
const BUILTIN_AGENTS: &[(&str, &str)] = &[("company-v1.AGENTS.md", include_str!("../../../kinds/company-v1.AGENTS.md"))];

//----------------------------------------------------------------------
// 종류 하나
//----------------------------------------------------------------------
#[derive(Debug, Clone, Deserialize)]
pub struct KindSpec {
    #[serde(default)]
    pub label: String, // 사람 · LLM 이 읽는 뜻
    pub folder: String, // 번들 폴더 ('regulations')
    #[serde(default)]
    pub folder_description: String, // 루트 index.md 의 폴더 설명
    pub doc_type: String,  // 문서 개념 type ('Regulation')
    pub unit_type: String, // 단위 개념 type ('Article')
    pub unit_word: String, // 단위를 부르는 말 ('조항' · '절')
    #[serde(default)]
    pub versioned: bool, // 같은 이름의 판을 잇는지 (옛 판 deprecated)
    #[serde(default)]
    pub chapter_index: bool, // 절이 많으면 장별 목록 파일을 만들지
    #[serde(default)]
    pub markers: Vec<String>, // 쓸 수 있는 절 표시
    #[serde(default)]
    pub summary: Vec<String>, // 요약 개념 type
}

//----------------------------------------------------------------------
// 요약 개념 type 하나
//----------------------------------------------------------------------
#[derive(Debug, Clone, Deserialize)]
pub struct SummaryTypeSpec {
    pub folder: String,
    #[serde(default)]
    pub folder_description: String,
    #[serde(default)]
    pub meaning: String, // 프롬프트에 넣는 뜻
    pub sections: Vec<String>, // 본문 절 순서 (모르는 절은 '기타')
    #[serde(default)]
    pub categories: Vec<String>, // category 로 쓸 수 있는 값 (빈 목록이면 category 를 쓰지 않음)
}

#[derive(Debug, Clone, Deserialize)]
pub struct FolderSpec {
    pub folder: String,
    #[serde(default)]
    pub folder_description: String,
}

//----------------------------------------------------------------------
// 종류 표 전체
//----------------------------------------------------------------------
#[derive(Debug, Clone, Deserialize)]
pub struct KindTable {
    pub name: String,
    pub kinds: indexmap_like::OrderedKinds,
    #[serde(default)]
    pub rule_kinds: BTreeMap<String, String>, // 규칙 판정기 종류 → 이 표의 종류
    pub summary_types: indexmap_like::OrderedSummary,
    pub sources: FolderSpec,
    #[serde(default)]
    pub chapter_folder: String,
    #[serde(default)]
    pub agents_template: String,
    #[serde(skip)]
    pub agents_text: String, // AGENTS.md 글 (읽은 뒤 채움)
}

//----------------------------------------------------------------------
// 넣은 순서를 지키는 표 (serde_json preserve_order Map 으로 읽어 Vec 으로)
//----------------------------------------------------------------------
pub mod indexmap_like {
    use super::{KindSpec, SummaryTypeSpec};
    use serde::{Deserialize, Deserializer};
    use serde_json::Value;

    #[derive(Debug, Clone, Default)]
    pub struct OrderedKinds(pub Vec<(String, KindSpec)>);
    #[derive(Debug, Clone, Default)]
    pub struct OrderedSummary(pub Vec<(String, SummaryTypeSpec)>);

    impl<'de> Deserialize<'de> for OrderedKinds {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let value = Value::deserialize(deserializer)?;
            let mut list: Vec<(String, KindSpec)> = Vec::new();
            if let Value::Object(map) = value {
                for (key, item) in map {
                    let spec: KindSpec = serde_json::from_value(item).map_err(serde::de::Error::custom)?;
                    list.push((key, spec));
                }
            }
            Ok(OrderedKinds(list))
        }
    }

    impl<'de> Deserialize<'de> for OrderedSummary {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let value = Value::deserialize(deserializer)?;
            let mut list: Vec<(String, SummaryTypeSpec)> = Vec::new();
            if let Value::Object(map) = value {
                for (key, item) in map {
                    let spec: SummaryTypeSpec = serde_json::from_value(item).map_err(serde::de::Error::custom)?;
                    list.push((key, spec));
                }
            }
            Ok(OrderedSummary(list))
        }
    }
}

impl KindTable {
    //------------------------------------------------------------------
    // 종류 표 읽기
    // -in : name_or_path = 'default' | 'company-v1' | '/…/kinds/my.yaml'
    // -out: Ok(KindTable)
    //------------------------------------------------------------------
    pub fn load(name_or_path: &str) -> Result<KindTable, String> {
        // 1) 글 고르기 (박힌 이름 → 파일)
        let wanted = if name_or_path.is_empty() { "default" } else { name_or_path };
        let mut text: Option<String> = None;
        let mut base_dir: Option<std::path::PathBuf> = None;
        for (name, builtin_text) in BUILTIN_KINDS {
            if *name == wanted {
                text = Some(builtin_text.to_string());
            }
        }
        if text.is_none() {
            let path = Path::new(wanted);
            match std::fs::read_to_string(path) {
                Ok(file_text) => {
                    text = Some(file_text);
                    base_dir = path.parent().map(|parent| parent.to_path_buf());
                }
                Err(error) => return Err(format!("종류 표를 읽을 수 없음 {}: {}", wanted, error)),
            }
        }

        // 2) YAML → 구조체
        let map = match load_yaml_mapping(&text.unwrap()) {
            Ok(Some(map)) => map,
            Ok(None) => return Err("종류 표가 YAML 매핑이 아님".to_string()),
            Err(error) => return Err(format!("종류 표 YAML 오류: {}", error)),
        };
        let mut table: KindTable = match serde_json::from_value(Value::Object(map)) {
            Ok(table) => table,
            Err(error) => return Err(format!("종류 표 모양 오류: {}", error)),
        };
        if table.kinds.0.is_empty() {
            return Err("종류 표에 kinds 가 없음".to_string());
        }
        if table.chapter_folder.is_empty() {
            table.chapter_folder = "장".to_string();
        }

        // 3) AGENTS.md — 템플릿이 있으면 그 글, 없으면 표로 만든다
        if table.agents_template.is_empty() {
            table.agents_text = table.make_agents_text();
        } else {
            let mut found: Option<String> = None;
            for (name, builtin_text) in BUILTIN_AGENTS {
                if *name == table.agents_template {
                    found = Some(builtin_text.to_string());
                }
            }
            if found.is_none() {
                let template_path = match &base_dir {
                    Some(dir) => dir.join(&table.agents_template),
                    None => std::path::PathBuf::from(&table.agents_template),
                };
                match std::fs::read_to_string(&template_path) {
                    Ok(file_text) => found = Some(file_text),
                    Err(error) => {
                        return Err(format!("AGENTS 템플릿을 읽을 수 없음 {}: {}", template_path.display(), error))
                    }
                }
            }
            table.agents_text = found.unwrap();
        }
        Ok(table)
    }

    //------------------------------------------------------------------
    // 종류 이름으로 찾기 (없으면 None)
    //------------------------------------------------------------------
    pub fn get(&self, kind: &str) -> Option<&KindSpec> {
        self.kinds.0.iter().find(|(name, _)| name == kind).map(|(_, spec)| spec)
    }

    //------------------------------------------------------------------
    // 종류 이름으로 찾기 (없으면 마지막 종류 — 보통 other)
    //------------------------------------------------------------------
    pub fn spec(&self, kind: &str) -> KindSpec {
        match self.get(kind) {
            Some(spec) => spec.clone(),
            None => self.kinds.0.last().unwrap().1.clone(),
        }
    }

    //------------------------------------------------------------------
    // 종류 이름 목록
    //------------------------------------------------------------------
    pub fn kind_names(&self) -> Vec<String> {
        self.kinds.0.iter().map(|(name, _)| name.clone()).collect()
    }

    //------------------------------------------------------------------
    // 규칙 판정기 종류('regulation' · 'manual' · 'casebook') → 이 표의 종류
    //------------------------------------------------------------------
    pub fn rule_kind(&self, rule_name: &str) -> String {
        match self.rule_kinds.get(rule_name) {
            Some(kind) => kind.clone(),
            None => rule_name.to_string(),
        }
    }

    //------------------------------------------------------------------
    // 요약 개념 type 찾기
    //------------------------------------------------------------------
    pub fn summary_type(&self, type_name: &str) -> Option<&SummaryTypeSpec> {
        self.summary_types.0.iter().find(|(name, _)| name == type_name).map(|(_, spec)| spec)
    }

    //------------------------------------------------------------------
    // 루트 index.md 폴더 설명 (폴더 이름 → 설명, 먼저 나온 것)
    //------------------------------------------------------------------
    pub fn folder_description(&self, folder: &str) -> String {
        for (_, spec) in &self.kinds.0 {
            if spec.folder == folder {
                return spec.folder_description.clone();
            }
        }
        for (_, spec) in &self.summary_types.0 {
            if spec.folder == folder {
                return spec.folder_description.clone();
            }
        }
        if self.sources.folder == folder {
            return self.sources.folder_description.clone();
        }
        String::new()
    }

    //------------------------------------------------------------------
    // 판을 잇는 문서 type 목록
    //------------------------------------------------------------------
    pub fn versioned_doc_types(&self) -> Vec<String> {
        let mut types: Vec<String> = Vec::new();
        for (_, spec) in &self.kinds.0 {
            if spec.versioned && !types.contains(&spec.doc_type) {
                types.push(spec.doc_type.clone());
            }
        }
        types
    }

    //------------------------------------------------------------------
    // 규칙으로 만드는 type 전부 (지우기 대상 판단)
    //------------------------------------------------------------------
    pub fn structure_types(&self) -> Vec<String> {
        let mut types: Vec<String> = vec!["Reference".to_string(), "Chapter".to_string()];
        for (_, spec) in &self.kinds.0 {
            for type_name in [&spec.doc_type, &spec.unit_type] {
                if !types.contains(type_name) {
                    types.push(type_name.clone());
                }
            }
        }
        types
    }

    //------------------------------------------------------------------
    // 요약 개념 type 전부
    //------------------------------------------------------------------
    pub fn summary_type_names(&self) -> Vec<String> {
        self.summary_types.0.iter().map(|(name, _)| name.clone()).collect()
    }

    //------------------------------------------------------------------
    // 표로 AGENTS.md 만들기 (agents_template 이 없을 때)
    //------------------------------------------------------------------
    fn make_agents_text(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        lines.push("# 이 번들을 읽는 법 (사람 · 에이전트용)".to_string());
        lines.push(String::new());
        lines.push("이 파일은 `type` 이 없어서 OKF 개념이 아니다(SPEC §3.2). 번들의 구조와 각 `type` 의 뜻을 설명한다.".to_string());
        lines.push("생성기 `okf-builder` 의 요약 개념 프롬프트에도 이 내용이 그대로 들어간다.".to_string());
        lines.push(String::new());
        lines.push("## 폴더".to_string());
        lines.push(String::new());
        lines.push("| 폴더 | 내용 |".to_string());
        lines.push("|---|---|".to_string());
        let mut seen: Vec<String> = Vec::new();
        for (_, spec) in &self.kinds.0 {
            if seen.contains(&spec.folder) {
                continue;
            }
            seen.push(spec.folder.clone());
            lines.push(format!("| `{}/` | {} — 문서 한 판(`<이름>[@<시행일>].md`)과 그 {}들(`<이름>/`) |", spec.folder, spec.folder_description, spec.unit_word));
        }
        for (_, spec) in &self.summary_types.0 {
            lines.push(format!("| `{}/` | {} |", spec.folder, spec.folder_description));
        }
        lines.push(format!("| `{}/` | {} |", self.sources.folder, self.sources.folder_description));
        lines.push(String::new());
        lines.push("## type".to_string());
        lines.push(String::new());
        lines.push("| type | 뜻 | 만드는 방법 |".to_string());
        lines.push("|---|---|---|".to_string());
        let mut seen_types: Vec<String> = Vec::new();
        for (_, spec) in &self.kinds.0 {
            if !seen_types.contains(&spec.doc_type) {
                seen_types.push(spec.doc_type.clone());
                lines.push(format!("| `{}` | {} 문서의 한 판 | 규칙 (LLM 없음) |", spec.doc_type, spec.label));
            }
            if !seen_types.contains(&spec.unit_type) {
                seen_types.push(spec.unit_type.clone());
                lines.push(format!("| `{}` | 문서 안의 {} (근거 인용의 단위) | 규칙 (원문 그대로) |", spec.unit_type, spec.unit_word));
            }
        }
        lines.push("| `Chapter` | 절이 많은 문서의 장별 목록 (길 안내 전용) | 규칙 |".to_string());
        lines.push("| `Reference` | 원본 파일 (경로 · 형식 · 쪽수 · 지문) | 규칙 |".to_string());
        for (name, spec) in &self.summary_types.0 {
            lines.push(format!("| `{}` | {} | LLM + 인용 검사 |", name, spec.meaning));
        }
        lines.push(String::new());
        lines.push("## 출처와 신뢰".to_string());
        lines.push(String::new());
        lines.push("- 모든 개념은 `sources` 에 출처를 적고, 주장마다 본문 각주 `[^id]` 를 단다. 각주 id = `sources[].id`.".to_string());
        lines.push("- LLM 이 만든 개념은 각주별 **원문 인용**을 남긴다. 인용문이 원문에 없으면 생성기가 그 주장을 버린다.".to_string());
        lines.push("- 원문과 개념 요약이 다르면 **원문을 따른다.**".to_string());
        lines.join("\n") + "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_builtin() {
        let table = KindTable::load("default").unwrap();
        assert_eq!(table.spec("casebook").folder, "casebooks");
        let company = KindTable::load("company-v1").unwrap();
        assert_eq!(company.spec("casebook").folder, "manuals");
        assert_eq!(company.folder_description("manuals"), "조항 구조가 아닌 매뉴얼 · 사례집 · 안내 자료와 그 절");
        assert!(company.agents_text.starts_with("# 이 번들을 읽는 법"));
        assert_eq!(company.kind_names()[0], "regulation");
    }
}
