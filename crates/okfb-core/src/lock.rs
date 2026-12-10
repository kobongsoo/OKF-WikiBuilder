//----------------------------------------------------------------------
// 잠금 파일 okf.lock.json (설계서 4.7) — 문서별 구조 계획을 남겨 다시 만들어도 같은 결과 · 같은 id 가 나오게
// - 번들 루트에 둔다. .md 가 아니므로 OKF 개념이 아니다 (SPEC 상 무시됨). git 커밋에 넣는다
// - 같은 파일(sha 같음) → 계획을 다시 묻지 않음
// - 내용이 바뀐 파일 → 다시 묻되 kind · title(=slug) 은 잠긴 값을 지킴
// - plan_source 'override' → 사람이 고친 값이 늘 이김
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let mut lock = LockFile::load(&bundle_dir)?;
// lock.documents.insert(rel_path, entry);
// lock.save(&bundle_dir)?;
//--------------------------------------------------------------------------------

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

use crate::model::write_text;

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
pub const LOCK_FILE_NAME: &str = "okf.lock.json";
pub const LOCK_VERSION: u32 = 1;

//------------------------------------------------------------------
// 문서 하나의 잠긴 계획
//------------------------------------------------------------------
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LockEntry {
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub title: String, // 문서 이름 (slug 의 재료)
    #[serde(default)]
    pub slug: String, // 문서 파일 이름 ('경조사지원규정@2012-01-01')
    #[serde(default)]
    pub doc: String, // 문서 경로 (id_changes 비교용)
    #[serde(default)]
    pub effective_date: String,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub domains: String, // 주제 목록 지문 ('company@1a2b3c4d')
    #[serde(default)]
    pub unit: String, // 단위 표시 꼴 ('case' · 'heading_level:2')
    #[serde(default)]
    pub chapters: Vec<String>, // 장 표시 꼴들 (위 → 아래)
    #[serde(default)]
    pub summary: bool, // 요약 개념을 뽑을지
    #[serde(default)]
    pub plan_source: String, // 'llm' | 'rule' | 'override'
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub planned_at: String,
}

//------------------------------------------------------------------
// 잠금 파일 전체
//------------------------------------------------------------------
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockFile {
    #[serde(default)]
    pub lock_version: u32,
    #[serde(default)]
    pub builder: String,
    #[serde(default)]
    pub kinds: String,
    #[serde(default)]
    pub documents: BTreeMap<String, LockEntry>, // 원본 경로 → 계획
}

impl Default for LockFile {
    fn default() -> Self {
        LockFile {
            lock_version: LOCK_VERSION,
            builder: env!("CARGO_PKG_VERSION").to_string(),
            kinds: String::new(),
            documents: BTreeMap::new(),
        }
    }
}

impl LockFile {
    //------------------------------------------------------------------
    // 읽기 (없으면 빈 잠금)
    //------------------------------------------------------------------
    pub fn load(bundle_dir: &Path) -> Result<LockFile, String> {
        let path = bundle_dir.join(LOCK_FILE_NAME);
        if !path.is_file() {
            return Ok(LockFile::default());
        }
        let text = std::fs::read_to_string(&path).map_err(|error| format!("{}: {}", path.display(), error))?;
        serde_json::from_str(&text).map_err(|error| format!("잠금 파일 오류 {}: {}", path.display(), error))
    }

    //------------------------------------------------------------------
    // 쓰기 (내용이 같으면 쓰지 않음)
    //------------------------------------------------------------------
    pub fn save(&self, bundle_dir: &Path) -> Result<bool, String> {
        let text = serde_json::to_string_pretty(self).map_err(|error| error.to_string())? + "\n";
        write_text(&bundle_dir.join(LOCK_FILE_NAME), &text)
    }
}
