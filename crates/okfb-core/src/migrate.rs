//----------------------------------------------------------------------
// 판 옮기기 (설계서 4.10.4) — 이미 있는 번들을 다른 OKF 판으로 다시 쓴다 (원본 파싱 · LLM 없이)
// - 번들 index.md 의 okf_version 판 프로필로 읽어 내부 모델로 되돌린 뒤, 새 판 프로필로 다시 쓴다
// - 문서 id(경로)는 바꾸지 않는다
// - log.md 에 'OKF 0.3 → 0.4 옮김' 한 줄
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let report = migrate_bundle(&bundle_dir, &to_profile, &builder.profile, "2026-12-10T10:00:00+09:00", false)?;
//--------------------------------------------------------------------------------

use serde_json::{json, Value};
use std::path::Path;

use crate::finalize::append_log;
use crate::format::FormatProfile;
use crate::model::{dump_concept, dump_frontmatter_text, load_bundle, read_text, split_frontmatter, value_text, write_text};

//------------------------------------------------------------------
// 번들이 쓰는 판 읽기 (루트 index.md 앞머리, 없으면 '')
//------------------------------------------------------------------
pub fn bundle_okf_version(bundle_dir: &Path) -> String {
    let index_path = bundle_dir.join("index.md");
    let text = match read_text(&index_path) {
        Ok(text) => text,
        Err(_) => return String::new(),
    };
    let (meta, _, _) = split_frontmatter(&text);
    match meta {
        Some(meta) => value_text(meta.get("okf_version")),
        None => String::new(),
    }
}

//------------------------------------------------------------------
// 번들 판에 맞는 형식 프로필 (DLL 에 박힌 것, 모르는 판이면 오류)
//------------------------------------------------------------------
// [bong][2026-12-10] 아는 프로필 여럿 중 판이 맞는 것 (바깥 프로필 파일로 연 새 판 → 옛 판으로 되돌릴 때)
pub fn profile_for_bundle(bundle_dir: &Path, known: &[&FormatProfile]) -> Result<FormatProfile, String> {
    let version = bundle_okf_version(bundle_dir);
    if version.is_empty() {
        return Ok(known[0].clone()); // 판이 없으면 첫 프로필로 (검사에서 걸러짐)
    }
    for profile in known {
        if profile.okf_version == version {
            return Ok((*profile).clone());
        }
    }
    FormatProfile::load(Some(&version), None)
}

//------------------------------------------------------------------
// 판 옮기기
// -in : bundle_dir = 번들, to_profile = 새 판 프로필, now = 기록 시각, dry_run = 쓰지 않고 세기만
// -out: Ok(결과 JSON)
//------------------------------------------------------------------
// -in : current = 핸들의 형식 프로필 (번들이 그 판이면 그것으로 읽음)
pub fn migrate_bundle(bundle_dir: &Path, to_profile: &FormatProfile, current: &FormatProfile, now: &str, dry_run: bool) -> Result<Value, String> {
    // 1) 지금 판으로 읽기
    let from_profile = profile_for_bundle(bundle_dir, &[to_profile, current])?;
    let bundle = load_bundle(bundle_dir, &from_profile)?;
    if from_profile.okf_version == to_profile.okf_version && from_profile.adapter == to_profile.adapter {
        return Ok(json!({"ok": true, "from": from_profile.okf_version, "to": to_profile.okf_version, "written": 0, "note": "같은 판"}));
    }

    // 2) 개념마다 새 판으로 다시 쓰기 (내부 모델은 그대로)
    let mut written = 0usize;
    for concept in &bundle.concepts {
        let text = dump_concept(&concept.meta, &concept.body, to_profile);
        if !dry_run && write_text(&bundle_dir.join(&concept.rel_path), &text)? {
            written += 1;
        }
    }

    // 3) 루트 index.md 의 okf_version
    let index_path = bundle_dir.join(&to_profile.reserved_files.index.name);
    if !dry_run && index_path.is_file() {
        let (meta, body, _) = split_frontmatter(&read_text(&index_path)?);
        let mut meta = meta.unwrap_or_default();
        meta.insert("okf_version".to_string(), json!(to_profile.okf_version));
        write_text(&index_path, &dump_frontmatter_text(&meta, &body))?;
    }

    // 4) log.md
    if !dry_run {
        let line = format!("**판 옮김**: OKF {} → {} (개념 {}개 다시 씀)", from_profile.okf_version, to_profile.okf_version, written);
        append_log(bundle_dir, &now[..10], &[line], to_profile)?;
    }
    Ok(json!({
        "ok": true, "from": from_profile.okf_version, "to": to_profile.okf_version,
        "concepts": bundle.concepts.len(), "written": written, "id_changes": [], "dry_run": dry_run,
    }))
}
