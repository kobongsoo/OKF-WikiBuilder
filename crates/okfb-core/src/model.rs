//----------------------------------------------------------------------
// 번들 · 개념 모델 — 개념 파일 읽기 · 쓰기, 번들 폴더 훑기, 링크 풀기 (okf.io · okf.model 을 옮김)
// - 앞머리는 내부 이름(v0.3 이름)으로 갖고, 파일과 오갈 때 FormatProfile 로 이름을 바꾼다 (설계서 4.10)
// - 출처 : OKF v0.3 SPEC §3 · §4 · §6
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let bundle = load_bundle("/…/bundles/company", &profile)?;
// let text = dump_concept(&meta, "# 본문\n…", &profile);
//--------------------------------------------------------------------------------

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

use crate::format::FormatProfile;
use crate::text::{nfc, py_strip};
use crate::yaml::{dump_yaml, load_yaml_mapping};

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
pub const FRONTMATTER_DELIMITER: &str = "---"; // 앞머리 시작 · 끝 줄 (§4)

// 마크다운 링크 [글](<대상>) · [글](대상 "제목") — 1번 묶음 = 꺾쇠 꼴, 2번 묶음 = 맨 꼴
pub static MARKDOWN_LINK: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"\[(?:[^\[\]]|\\\[|\\\])*\]\(\s*",
        r#"(?:<([^>\n]+)>|((?:[^()\s]|\([^()\s]*\))+))"#,
        r#"(?:\s+"[^"]*")?\s*\)"#
    ))
    .unwrap()
});
static SCHEME: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9+.\-]*:").unwrap());

//------------------------------------------------------------------
// 링크 매치에서 대상 글 꺼내기
//------------------------------------------------------------------
pub fn link_target_of(captures: &regex::Captures) -> String {
    if let Some(angle) = captures.get(1) {
        return angle.as_str().to_string();
    }
    match captures.get(2) {
        Some(bare) => bare.as_str().to_string(),
        None => String::new(),
    }
}

//------------------------------------------------------------------
// 마크다운 글을 앞머리 · 본문으로 나누기 (§4)
// -in : text = '---\ntype: Article\n---\n# 본문'
// -out: (meta:Option<Map> (앞머리 없으면 None, 판 이름 그대로), body:String, error:String)
//       error = ''=정상 | 'yaml:…' | 'not_mapping' | 'unclosed'
//------------------------------------------------------------------
pub fn split_frontmatter(text: &str) -> (Option<Map<String, Value>>, String, String) {
    // 1) 첫 줄이 '---' 가 아니면 앞머리 없음
    let lines: Vec<&str> = text.split('\n').collect();
    let first_line = lines[0].trim_end_matches('\r').trim_start_matches('\u{feff}'); // BOM 대비
    if first_line != FRONTMATTER_DELIMITER {
        return (None, text.to_string(), String::new());
    }

    // 2) 닫는 '---' 찾기
    let mut end_index: Option<usize> = None;
    for line_index in 1..lines.len() {
        if lines[line_index].trim_end_matches('\r') == FRONTMATTER_DELIMITER {
            end_index = Some(line_index);
            break;
        }
    }
    let end_index = match end_index {
        Some(index) => index,
        None => return (None, text.to_string(), "unclosed".to_string()),
    };

    // 3) YAML 읽기
    let yaml_text = lines[1..end_index].join("\n");
    let body = lines[end_index + 1..].join("\n");
    match load_yaml_mapping(&yaml_text) {
        Ok(Some(map)) => (Some(map), body, String::new()),
        Ok(None) => (None, body, "not_mapping".to_string()),
        Err(error) => (None, body, error),
    }
}

//------------------------------------------------------------------
// 앞머리(판 이름) + 본문을 OKF 마크다운 글로 (okf.io.dump_concept 와 같은 꼴)
// -in : meta = 파일에 쓸 앞머리 (이미 판 이름), body = 본문
// -out: String = '---\ntype: Article\n…\n---\n\n# 본문…\n'
//------------------------------------------------------------------
pub fn dump_frontmatter_text(meta: &Map<String, Value>, body: &str) -> String {
    let yaml_text = dump_yaml(meta);
    let body_text = body.trim_matches('\n');
    format!("{}\n{}{}\n\n{}\n", FRONTMATTER_DELIMITER, yaml_text, FRONTMATTER_DELIMITER, body_text)
}

//------------------------------------------------------------------
// 내부 앞머리 + 본문 → 이 판의 개념 파일 글
//------------------------------------------------------------------
pub fn dump_concept(meta: &Map<String, Value>, body: &str, profile: &FormatProfile) -> String {
    let external = profile.to_external(meta);
    dump_frontmatter_text(&external, body)
}

//------------------------------------------------------------------
// 파일 읽기 (UTF-8)
//------------------------------------------------------------------
pub fn read_text(path: &Path) -> Result<String, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) => Err(format!("{}: {}", path.display(), error)),
    }
}

//------------------------------------------------------------------
// 파일 쓰기 (폴더가 없으면 만듦) => 내용이 같으면 쓰지 않음 (git diff · 수정 시각을 깨끗하게)
// -out: Ok(true) = 실제로 씀
//------------------------------------------------------------------
pub fn write_text(path: &Path, text: &str) -> Result<bool, String> {
    if path.is_file() {
        if let Ok(existing) = fs::read_to_string(path) {
            if existing == text {
                return Ok(false);
            }
        }
    }
    if let Some(folder) = path.parent() {
        if let Err(error) = fs::create_dir_all(folder) {
            return Err(format!("{}: {}", folder.display(), error));
        }
    }
    match fs::write(path, text) {
        Ok(_) => Ok(true),
        Err(error) => Err(format!("{}: {}", path.display(), error)),
    }
}

//------------------------------------------------------------------
// 번들 안 경로 → 개념 id (§3 : 경로에서 .md 를 뺀 것)
//------------------------------------------------------------------
pub fn concept_id_from_path(rel_path: &str) -> String {
    let normalized = nfc(&rel_path.replace('\\', "/"));
    match normalized.strip_suffix(".md") {
        Some(stem) => stem.to_string(),
        None => normalized,
    }
}

//------------------------------------------------------------------
// 퍼센트 인코딩 풀기 (%EA%B2%BD → 경), 깨진 것은 그대로
//------------------------------------------------------------------
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let has_two_after = index + 2 < bytes.len();
        if bytes[index] == b'%' && has_two_after {
            // 바이트로 16진수 두 자리 읽기 (글자 경계를 자르지 않게 바이트 단위로)
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                decoded.push((high * 16 + low) as u8);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).to_string()
}

//------------------------------------------------------------------
// posixpath.normpath 와 같게 '..' · '.' 정리
// -in : path = 'benefits/../regulations/x.md'
// -out: String = 'regulations/x.md' (빈 경로는 '.')
//------------------------------------------------------------------
pub fn normpath(path: &str) -> String {
    let is_absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            let can_pop = !parts.is_empty() && *parts.last().unwrap() != "..";
            if can_pop {
                parts.pop();
            } else if !is_absolute {
                parts.push(".."); // 루트 밖으로 나감
            }
            continue;
        }
        parts.push(part);
    }
    let joined = parts.join("/");
    if is_absolute {
        return format!("/{}", joined);
    }
    if joined.is_empty() {
        return ".".to_string();
    }
    joined
}

//------------------------------------------------------------------
// 링크 · 경로 필드 값을 번들 안 경로로 풀기 (§6.2)
// => '/' 로 시작하면 번들 루트 기준, 아니면 프로필의 relative_base (v0.3 = 그 파일의 폴더)
// -in : value = '../regulations/경조사지원규정@2012-01-01.md' | '/sources/x.md'
// -in : from_rel_path = 'benefits/경조금.md'
// -out: Option<String> = 번들 안 경로, 외부(스킴 · 루트 밖)면 None
//------------------------------------------------------------------
pub fn resolve_bundle_path(value: &str, from_rel_path: &str, profile: &FormatProfile) -> Option<String> {
    let stripped = py_strip(value);
    if stripped.is_empty() {
        return None;
    }
    // 1) 조각 · 질의 떼기
    let without_fragment = stripped.split('#').next().unwrap_or("");
    let target = without_fragment.split('?').next().unwrap_or("");
    if target.is_empty() {
        return None; // '#절' 만 있는 같은 문서 안 링크
    }
    // 2) 스킴이 있으면 외부
    if SCHEME.is_match(target) {
        return None;
    }
    // 3) 퍼센트 인코딩 풀기
    let decoded = nfc(&percent_decode(target));
    // 4) 기준 폴더
    let root_prefix = profile.links.root_prefix.as_str();
    let joined: String = if !root_prefix.is_empty() && decoded.starts_with(root_prefix) {
        decoded.trim_start_matches('/').to_string()
    } else if profile.links.relative_base == "root" {
        decoded.clone()
    } else {
        let from = nfc(&from_rel_path.replace('\\', "/"));
        let base_folder = match from.rfind('/') {
            Some(position) => from[..position].to_string(),
            None => String::new(),
        };
        if base_folder.is_empty() {
            decoded.clone()
        } else {
            format!("{}/{}", base_folder, decoded)
        }
    };
    // 5) 정리, 루트 밖이면 외부
    let normalized = normpath(&joined);
    if normalized.starts_with("..") || normalized == "." {
        return None;
    }
    Some(normalized)
}

//######################################################################################################
// 개념 하나
//######################################################################################################
#[derive(Debug, Clone)]
pub struct Concept {
    pub rel_path: String,          // 번들 안 경로 ('regulations/x.md')
    pub meta: Map<String, Value>,  // 앞머리 (내부 이름)
    pub body: String,              // 본문
}

impl Concept {
    //------------------------------------------------------------------
    // type
    //------------------------------------------------------------------
    pub fn type_name(&self) -> String {
        value_text(self.meta.get("type"))
    }

    //------------------------------------------------------------------
    // title (없으면 파일 이름)
    //------------------------------------------------------------------
    pub fn title(&self) -> String {
        let title = value_text(self.meta.get("title"));
        if !title.is_empty() {
            return title;
        }
        let concept_id = concept_id_from_path(&self.rel_path);
        match concept_id.rfind('/') {
            Some(position) => concept_id[position + 1..].to_string(),
            None => concept_id,
        }
    }

    //------------------------------------------------------------------
    // description
    //------------------------------------------------------------------
    pub fn description(&self) -> String {
        value_text(self.meta.get("description"))
    }

    //------------------------------------------------------------------
    // status (없으면 판의 기본값)
    //------------------------------------------------------------------
    pub fn status(&self, profile: &FormatProfile) -> String {
        let status = value_text(self.meta.get("status"));
        let trimmed = py_strip(&status);
        if trimmed.is_empty() {
            return profile.status_default();
        }
        trimmed.to_string()
    }

    //------------------------------------------------------------------
    // 본문 링크 대상들 (번들 안 경로, 중복 없이)
    //------------------------------------------------------------------
    pub fn body_link_targets(&self, profile: &FormatProfile) -> Vec<String> {
        let mut targets: Vec<String> = Vec::new();
        for captures in MARKDOWN_LINK.captures_iter(&self.body) {
            let raw_target = link_target_of(&captures);
            if let Some(resolved) = resolve_bundle_path(&raw_target, &self.rel_path, profile) {
                if !targets.contains(&resolved) {
                    targets.push(resolved);
                }
            }
        }
        targets
    }
}

//------------------------------------------------------------------
// 앞머리 값 → 글 (Python str(value or ""))
//------------------------------------------------------------------
pub fn value_text(value: Option<&Value>) -> String {
    match value {
        None => String::new(),
        Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(flag)) => {
            if *flag {
                "True".to_string()
            } else {
                String::new()
            }
        }
        Some(Value::Number(number)) => {
            if number.as_f64() == Some(0.0) {
                String::new() // Python 에서 0 은 거짓
            } else {
                number.to_string()
            }
        }
        Some(other) => other.to_string(),
    }
}

//######################################################################################################
// 번들 하나
//######################################################################################################
#[derive(Debug, Default)]
pub struct Bundle {
    pub root: PathBuf,                     // 번들 루트
    pub metadata: Map<String, Value>,      // 루트 index.md 앞머리
    pub concepts: Vec<Concept>,            // 개념들 (폴더 훑은 순서)
    pub reserved_files: Vec<String>,       // index.md · log.md 경로
    pub non_concepts: Vec<String>,         // type 없는 .md (README · AGENTS)
    pub assets: Vec<String>,               // .md 가 아닌 파일
    pub parse_errors: Vec<(String, String)>, // (경로, 오류) — 앞머리가 깨진 .md
}

impl Bundle {
    //------------------------------------------------------------------
    // 번들의 OKF 판
    //------------------------------------------------------------------
    pub fn okf_version(&self) -> String {
        value_text(self.metadata.get("okf_version"))
    }

    //------------------------------------------------------------------
    // 경로로 개념 찾기
    //------------------------------------------------------------------
    pub fn concept_at(&self, rel_path: &str) -> Option<&Concept> {
        self.concepts.iter().find(|concept| concept.rel_path == rel_path)
    }
}

//------------------------------------------------------------------
// 폴더 훑기 (os.walk topdown 순서 — 폴더 안 파일 먼저(이름순), 그다음 하위 폴더(이름순))
// => '.' 으로 시작하는 파일 · 폴더는 번들에 속하지 않음 (§3.2)
//------------------------------------------------------------------
fn walk_files(root: &Path, folder: &Path, files: &mut Vec<String>) {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    let mut file_names: Vec<String> = Vec::new();
    let mut folder_names: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        if file_type.is_dir() {
            folder_names.push(name);
        } else if file_type.is_file() {
            file_names.push(name);
        }
        // 심볼릭 링크는 따라가지 않음 (번들 밖을 가리킬 수 있음)
    }
    file_names.sort();
    folder_names.sort();
    for name in &file_names {
        let abs_path = folder.join(name);
        let rel_path = abs_path.strip_prefix(root).unwrap_or(&abs_path).to_string_lossy().replace('\\', "/");
        files.push(nfc(&rel_path));
    }
    for name in &folder_names {
        walk_files(root, &folder.join(name), files);
    }
}

//------------------------------------------------------------------
// 번들 읽기
// -in : root = 번들 루트, profile = 형식 프로필
// -out: Ok(Bundle) | Err(오류)
//------------------------------------------------------------------
pub fn load_bundle(root: &Path, profile: &FormatProfile) -> Result<Bundle, String> {
    if !root.is_dir() {
        return Err(format!("번들 폴더 없음: {}", root.display()));
    }
    let mut bundle = Bundle { root: root.to_path_buf(), ..Default::default() };
    let index_name = profile.reserved_files.index.name.clone();
    let log_name = profile.reserved_files.log.name.clone();

    let mut files: Vec<String> = Vec::new();
    walk_files(root, root, &mut files);
    for rel_path in files {
        let file_name = rel_path.rsplit('/').next().unwrap_or("").to_string();
        if !file_name.ends_with(".md") {
            bundle.assets.push(rel_path);
            continue;
        }
        // 예약 파일
        if file_name == index_name || file_name == log_name {
            if rel_path == index_name {
                if let Ok(text) = read_text(&root.join(&rel_path)) {
                    let (meta, _, _) = split_frontmatter(&text);
                    if let Some(meta) = meta {
                        bundle.metadata = meta;
                    }
                }
            }
            bundle.reserved_files.push(rel_path);
            continue;
        }
        // 개념 후보
        let text = match read_text(&root.join(&rel_path)) {
            Ok(text) => text,
            Err(error) => {
                bundle.parse_errors.push((rel_path, error));
                continue;
            }
        };
        let (meta, body, error) = split_frontmatter(&text);
        if !error.is_empty() {
            bundle.parse_errors.push((rel_path, error));
            continue;
        }
        let internal_meta = match meta {
            Some(meta) => profile.to_internal(&meta),
            None => {
                bundle.non_concepts.push(rel_path);
                continue;
            }
        };
        let type_text = value_text(internal_meta.get("type"));
        if py_strip(&type_text).is_empty() {
            bundle.non_concepts.push(rel_path); // README · AGENTS 같은 파일
            continue;
        }
        bundle.concepts.push(Concept { rel_path, meta: internal_meta, body });
    }
    Ok(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_paths() {
        let profile = FormatProfile::load(Some("0.3"), None).unwrap();
        assert_eq!(resolve_bundle_path("/sources/x.md", "benefits/a.md", &profile), Some("sources/x.md".to_string()));
        assert_eq!(resolve_bundle_path("../regulations/x.md", "benefits/a.md", &profile), Some("regulations/x.md".to_string()));
        assert_eq!(resolve_bundle_path("x/y.md", "regulations/a.md", &profile), Some("regulations/x/y.md".to_string()));
        assert_eq!(resolve_bundle_path("arag-dataset:a/b.doc", "sources/a.md", &profile), None);
        assert_eq!(resolve_bundle_path("../../x.md", "a.md", &profile), None);
    }

    #[test]
    fn frontmatter_roundtrip() {
        let (meta, body, error) = split_frontmatter("---\ntype: Article\ntitle: '0.3'\n---\n\n# 본문\n");
        assert_eq!(error, "");
        let meta = meta.unwrap();
        assert_eq!(meta.get("title").unwrap(), "0.3");
        assert_eq!(body, "\n# 본문\n");
    }
}
