//----------------------------------------------------------------------
// ⑧ 개념 파일 쓰기 (설계서 4.9) — generated · verified 를 붙이고, 내용이 같으면 그대로 둔다 (okf_gen.writer 를 옮김)
// - generated.at = 내용이 마지막으로 의미 있게 바뀐 시각 (SPEC §5.2) → 내용이 같으면 옛 값을 유지
// - 내용이 바뀌면 : generated.at 을 지금으로, 옛 verified 는 이력으로 남기고(§5.3) 새 기계 확인을 더한다
// - 이번 실행에서 만들지 않은 생성기 파일은 지운다 → 사람이 만든 파일(generated.by 가 생성기가 아님)은 절대 지우지 않음
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let mut writer = ConceptWriter::new(root, "2026-12-10T10:00:00+09:00", &profile, dry_run);
// writer.write(&draft, "process:okf-builder/0.1.0", Some("process:okf-validate/0.1.0"))?;
// writer.remove_stale(&produced_types, "process:okf-builder")?;
//--------------------------------------------------------------------------------

use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::format::FormatProfile;
use crate::model::{dump_concept, load_bundle, read_text, split_frontmatter, value_text, write_text};
use crate::structure::ConceptDraft;

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
const TRUST_KEYS: &[&str] = &["generated", "verified"]; // 내용 비교에서 빼는 키 (내부 이름)

//------------------------------------------------------------------
// 생성기가 붙이는 키(generated · verified)를 뺀 앞머리 복사본
//------------------------------------------------------------------
pub fn strip_trust_keys(meta: &Map<String, Value>) -> Map<String, Value> {
    let mut stripped = Map::new();
    for (key, value) in meta {
        if TRUST_KEYS.contains(&key.as_str()) {
            continue;
        }
        stripped.insert(key.clone(), value.clone());
    }
    stripped
}

//######################################################################################################
// 개념 파일 쓰기
//######################################################################################################
pub struct ConceptWriter<'a> {
    root: PathBuf,                     // 번들 루트
    now: String,                       // 이번 실행 시각 (모든 파일에 같은 값)
    profile: &'a FormatProfile,        // 형식 프로필 (내부 이름 ↔ 판 이름)
    dry_run: bool,                     // true 면 파일을 쓰지 않고 세기만
    pub written_paths: BTreeSet<String>, // 이번에 다룬(쓴 · 그대로 둔) 경로
    pub added: Vec<String>,            // 새로 만든 경로
    pub updated: Vec<String>,          // 내용이 바뀐 경로
    pub unchanged: Vec<String>,        // 그대로인 경로
    pub removed: Vec<String>,          // 지운 경로
}

impl<'a> ConceptWriter<'a> {
    //------------------------------------------------------------------
    // 클래스 초기화
    //------------------------------------------------------------------
    pub fn new(root: &Path, now: &str, profile: &'a FormatProfile, dry_run: bool) -> ConceptWriter<'a> {
        ConceptWriter {
            root: root.to_path_buf(),
            now: now.to_string(),
            profile,
            dry_run,
            written_paths: BTreeSet::new(),
            added: Vec::new(),
            updated: Vec::new(),
            unchanged: Vec::new(),
            removed: Vec::new(),
        }
    }

    //------------------------------------------------------------------
    // 개념 하나 쓰기
    // -in : draft = {rel_path, meta, body}
    // -in : generated_by = 'process:okf-gen/0.1' | 'process:okf-gen/0.1+qwen4-q2'
    // -option : verified_by = 기계 확인 행위자 (None → 확인 이벤트를 붙이지 않음)
    // -out: Ok('added' | 'updated' | 'unchanged')
    //------------------------------------------------------------------
    pub fn write(&mut self, draft: &ConceptDraft, generated_by: &str, verified_by: Option<&str>) -> Result<&'static str, String> {
        let file_path = self.root.join(&draft.rel_path);
        let new_body = draft.body.trim_matches('\n').to_string();
        self.written_paths.insert(draft.rel_path.clone());

        // 1) 기존 파일과 비교 (생성기가 붙이는 키는 빼고, 내부 이름으로)
        let mut existing_meta: Option<Map<String, Value>> = None;
        if file_path.is_file() {
            let text = read_text(&file_path)?;
            let (meta, existing_body, error) = split_frontmatter(&text);
            if let Some(meta) = meta {
                if error.is_empty() {
                    let internal = self.profile.to_internal(&meta);
                    let same_meta = strip_trust_keys(&internal) == strip_trust_keys(&draft.meta);
                    let same_body = existing_body.trim_matches('\n') == new_body;
                    if same_meta && same_body {
                        self.unchanged.push(draft.rel_path.clone());
                        return Ok("unchanged");
                    }
                    existing_meta = Some(internal);
                }
            }
        }

        // 2) 새 앞머리 = 내용 키 + generated + verified (옛 확인 이벤트는 이력으로 유지)
        let mut meta = strip_trust_keys(&draft.meta);
        meta.insert("generated".to_string(), json!({"by": generated_by, "at": self.now}));
        let mut events: Vec<Value> = Vec::new();
        if let Some(existing) = &existing_meta {
            match existing.get("verified") {
                Some(Value::Object(single)) => events.push(Value::Object(single.clone())),
                Some(Value::Array(list)) => events.extend(list.iter().cloned()),
                _ => {}
            }
        }
        if let Some(verifier) = verified_by {
            events.push(json!({"by": verifier, "at": self.now}));
        }
        if !events.is_empty() {
            meta.insert("verified".to_string(), Value::Array(events));
        }

        // 3) 쓰기
        if !self.dry_run {
            let text = dump_concept(&meta, &new_body, self.profile);
            write_text(&file_path, &text)?;
        }
        if existing_meta.is_none() {
            self.added.push(draft.rel_path.clone());
            return Ok("added");
        }
        self.updated.push(draft.rel_path.clone());
        Ok("updated")
    }

    //------------------------------------------------------------------
    // 이번 실행에서 만들지 않은 생성기 개념 지우기
    // -in : produced_types = 이번 실행이 만든 type 들 (이 type 만 지우기 대상)
    // -in : generator_prefix = 'process:okf-builder' (이 글로 시작하는 generated.by 만 지움)
    // -out: Ok(지운 경로들)
    //------------------------------------------------------------------
    pub fn remove_stale(&mut self, produced_types: &[String], generator_prefix: &str) -> Result<Vec<String>, String> {
        if produced_types.is_empty() {
            return Ok(Vec::new());
        }
        let bundle = load_bundle(&self.root, self.profile)?;
        for concept in &bundle.concepts {
            if self.written_paths.contains(&concept.rel_path) {
                continue;
            }
            let type_name = concept.type_name();
            if !produced_types.contains(&type_name.trim().to_string()) {
                continue;
            }
            let generated_by = match concept.meta.get("generated") {
                Some(Value::Object(generated)) => value_text(generated.get("by")),
                _ => String::new(),
            };
            if !generated_by.starts_with(generator_prefix) {
                continue; // 사람이 만든 파일은 건드리지 않음
            }
            if !self.dry_run {
                let target = self.root.join(&concept.rel_path);
                if let Err(error) = fs::remove_file(&target) {
                    return Err(format!("{}: {}", target.display(), error));
                }
            }
            self.removed.push(concept.rel_path.clone());
        }
        if !self.dry_run {
            remove_empty_folders(&self.root, &self.root, self.profile.reserved_files.index.name.as_str());
        }
        Ok(self.removed.clone())
    }
}

//------------------------------------------------------------------
// 개념이 하나도 없는 폴더 지우기 (index.md 만 남은 폴더 포함, '.' 폴더 · 루트는 그대로)
// => 아래에서 위로 (os.walk topdown=False 와 같은 차례)
// -out: bool = 이 폴더를 지웠는지
//------------------------------------------------------------------
fn remove_empty_folders(root: &Path, folder: &Path, index_name: &str) -> bool {
    // 1) 하위 폴더 먼저
    if let Ok(entries) = fs::read_dir(folder) {
        let mut sub_folders: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let is_dir = entry.file_type().map(|file_type| file_type.is_dir()).unwrap_or(false);
            if is_dir && !(folder == root && name.starts_with('.')) {
                sub_folders.push(entry.path());
            }
        }
        for sub_folder in sub_folders {
            remove_empty_folders(root, &sub_folder, index_name);
        }
    }
    if folder == root {
        return false;
    }

    // 2) 남은 것이 없거나 index.md 하나뿐이면 지움
    let mut remaining: Vec<String> = Vec::new();
    if let Ok(entries) = fs::read_dir(folder) {
        for entry in entries.flatten() {
            remaining.push(entry.file_name().to_string_lossy().to_string());
        }
    }
    let only_index = remaining.len() == 1 && remaining[0] == index_name;
    if remaining.is_empty() || only_index {
        for name in &remaining {
            let _ = fs::remove_file(folder.join(name));
        }
        let _ = fs::remove_dir(folder);
        return true;
    }
    false
}
