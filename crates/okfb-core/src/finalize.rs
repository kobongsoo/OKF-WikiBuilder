//----------------------------------------------------------------------
// ⑥ 판 잇기 · ⑧ index.md · log.md · AGENTS.md (okf_gen.finalize 를 옮김)
// - 판 잇기 : 같은 이름의 판들을 시행일 순으로 놓고 옛 판(과 그 단위)에 deprecated + superseded_by
// - index.md : 폴더마다 다시 만든다 (루트 index.md 의 앞머리는 반드시 유지 — SPEC §8.1 MUST)
// - log.md : 맨 위 오늘 날짜 아래에 추가 · 변경 · 삭제를 적는다 (최근 날짜가 위, 앞머리 없음 §9)
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// link_versions(&mut drafts, &kinds.versioned_doc_types(), &host);
// write_indexes(root, &bundle_info, &kinds, &profile)?;
// append_log(root, "2026-12-10", &lines, &profile)?;
//--------------------------------------------------------------------------------

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::format::FormatProfile;
use crate::kinds::KindTable;
use crate::model::{dump_frontmatter_text, load_bundle, read_text, split_frontmatter, value_text, write_text, Concept};
use crate::options::{BundleOptions, HostOptions};
use crate::structure::ConceptDraft;

//------------------------------------------------------------------
// 옛 판 표시 (status: deprecated, superseded_by) — status 는 제자리, superseded_by 는 끝에
//------------------------------------------------------------------
fn mark_deprecated(meta: &mut Map<String, Value>, superseded_by: Option<String>) {
    meta.insert("status".to_string(), json!("deprecated"));
    if let Some(target) = superseded_by {
        meta.insert("superseded_by".to_string(), json!(target));
    }
}

//------------------------------------------------------------------
// 본문의 각주 정의 앞에 절 하나 끼워 넣기 (각주 정의는 본문 맨 끝에 두는 관례)
// -in : body = '# 개요\n…\n\n[^s1]: …', section = '# 판\n\n* …'
//------------------------------------------------------------------
pub fn insert_before_footnotes(body: &str, section: &str) -> String {
    let marker = "\n[^";
    match body.find(marker) {
        None => format!("{}\n\n{}", body.trim_end_matches('\n'), section),
        Some(position) => format!(
            "{}\n\n{}\n\n{}",
            body[..position].trim_end_matches('\n'),
            section,
            body[position..].trim_start_matches('\n')
        ),
    }
}

//------------------------------------------------------------------
// 판 잇기 — 메모리 안의 개념을 직접 고친다
// -in : drafts = 구조 단계 결과 전체
// -in : versioned_types = 판을 잇는 문서 type (['Regulation', 'Law'])
// -out: usize = 옛 판으로 표시한 문서 수
//------------------------------------------------------------------
pub fn link_versions(drafts: &mut [ConceptDraft], versioned_types: &[String], host: &HostOptions) -> usize {
    let mut linked_count = 0usize;
    let name_key = host.ext("name");
    let date_key = host.ext("effective-date");

    // 1) 경로 → 번호, 이름 → 판 번호 목록 (처음 나온 이름 순)
    let mut index_by_path: BTreeMap<String, usize> = BTreeMap::new();
    let mut names_in_order: Vec<String> = Vec::new();
    let mut versions_by_name: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, draft) in drafts.iter().enumerate() {
        index_by_path.insert(draft.rel_path.clone(), index);
        let type_name = value_text(draft.meta.get("type"));
        if !versioned_types.contains(&type_name) {
            continue;
        }
        let effective_date = value_text(draft.meta.get(&date_key));
        if effective_date.is_empty() {
            continue; // 시행일 모르는 판은 순서를 정할 수 없음
        }
        let name = value_text(draft.meta.get(&name_key));
        if !versions_by_name.contains_key(&name) {
            names_in_order.push(name.clone());
        }
        versions_by_name.entry(name).or_default().push(index);
    }
    let all_paths: Vec<String> = drafts.iter().map(|draft| draft.rel_path.clone()).collect(); // 경로 (원래 순서)

    // 2) 이름마다 시행일 순으로 잇기
    for name in names_in_order {
        let versions = versions_by_name[&name].clone();
        if versions.len() < 2 {
            continue;
        }
        let mut ordered = versions.clone();
        ordered.sort_by_key(|index| value_text(drafts[*index].meta.get(&date_key))); // 안정 정렬 (Python sorted 와 같음)

        // 판 목록 (모든 판의 본문 끝에 붙임)
        let mut version_lines: Vec<String> = Vec::new();
        for index in &ordered {
            let date = value_text(drafts[*index].meta.get(&date_key));
            version_lines.push(format!("* [{} {} 시행](</{}>)", name, date, drafts[*index].rel_path));
        }
        let version_section = format!("# 판\n\n{}", version_lines.join("\n"));

        for (position, index) in ordered.iter().enumerate() {
            drafts[*index].body = insert_before_footnotes(&drafts[*index].body, &version_section);
            let is_latest = position == ordered.len() - 1;
            if is_latest {
                continue;
            }
            // 옛 판 → 바로 다음 판으로
            let newer_path = drafts[ordered[position + 1]].rel_path.clone();
            mark_deprecated(&mut drafts[*index].meta, Some(format!("/{}", newer_path)));
            linked_count += 1;

            // 옛 판의 단위 → 다음 판에 같은 파일 이름(=같은 제목)이 있으면 그 단위로
            let old_path = drafts[*index].rel_path.clone();
            let old_folder = format!("{}/", &old_path[..old_path.len() - 3]);
            let new_folder = format!("{}/", &newer_path[..newer_path.len() - 3]);
            for rel_path in &all_paths {
                if !rel_path.starts_with(&old_folder) {
                    continue;
                }
                let candidate = format!("{}{}", new_folder, &rel_path[old_folder.len()..]);
                let target_index = index_by_path[rel_path];
                if index_by_path.contains_key(&candidate) {
                    mark_deprecated(&mut drafts[target_index].meta, Some(format!("/{}", candidate)));
                } else {
                    mark_deprecated(&mut drafts[target_index].meta, None);
                }
            }
        }
    }
    linked_count
}

//------------------------------------------------------------------
// 번들 기본 파일 준비 — AGENTS.md(type 설명), .gitignore(캐시 제외)
//------------------------------------------------------------------
pub fn prepare_bundle_files(root: &Path, kinds: &KindTable) -> Result<(), String> {
    if let Err(error) = std::fs::create_dir_all(root) {
        return Err(format!("{}: {}", root.display(), error));
    }
    write_text(&root.join("AGENTS.md"), &kinds.agents_text)?;
    write_text(&root.join(".gitignore"), ".okf-cache/\n")?;
    Ok(())
}

//------------------------------------------------------------------
// 폴더 하나의 하위 폴더 · 개념
//------------------------------------------------------------------
#[derive(Default)]
struct FolderChildren<'b> {
    folders: BTreeSet<String>,
    concepts: Vec<&'b Concept>,
}

//------------------------------------------------------------------
// index.md 다시 만들기 (폴더마다)
// -out: Ok(내용이 바뀐 index.md 수)
//------------------------------------------------------------------
pub fn write_indexes(root: &Path, bundle_info: &BundleOptions, kinds: &KindTable, profile: &FormatProfile, host: &HostOptions) -> Result<usize, String> {
    let mut written = 0usize;
    let bundle = load_bundle(root, profile)?;
    let index_name = profile.reserved_files.index.name.clone();

    // 1) 폴더 → (하위 폴더들, 개념들) — 처음 나온 순서
    let mut folder_order: Vec<String> = vec![String::new()];
    let mut children_by_folder: BTreeMap<String, FolderChildren> = BTreeMap::new();
    children_by_folder.insert(String::new(), FolderChildren::default());
    for concept in &bundle.concepts {
        let parts: Vec<&str> = concept.rel_path.split('/').collect();
        let folder = parts[..parts.len() - 1].join("/");
        for depth in 0..parts.len() - 1 {
            let parent = parts[..depth].join("/");
            let child = parts[..depth + 1].join("/");
            if !children_by_folder.contains_key(&parent) {
                folder_order.push(parent.clone());
                children_by_folder.insert(parent.clone(), FolderChildren::default());
            }
            children_by_folder.get_mut(&parent).unwrap().folders.insert(child.clone());
            if !children_by_folder.contains_key(&child) {
                folder_order.push(child.clone());
                children_by_folder.insert(child.clone(), FolderChildren::default());
            }
        }
        if !children_by_folder.contains_key(&folder) {
            folder_order.push(folder.clone());
            children_by_folder.insert(folder.clone(), FolderChildren::default());
        }
        children_by_folder.get_mut(&folder).unwrap().concepts.push(concept);
    }

    // 2) 폴더마다 index.md 쓰기
    for folder in &folder_order {
        let children = &children_by_folder[folder];
        let mut body = render_index_body(folder, children, kinds, profile);
        if folder.is_empty() {
            // [bong][2026-12-10] 루트에는 주제별 묶음 목록을 더함 (설계서 4.11.2 — 주제가 있는 문서가 있을 때만)
            let domain_section = render_domain_section(&bundle, host);
            if !domain_section.is_empty() {
                body = format!("{}\n\n{}", body, domain_section);
            }
        }
        let index_path = if folder.is_empty() { root.join(&index_name) } else { root.join(folder).join(&index_name) };
        let text = if folder.is_empty() {
            // 루트 : 기존 앞머리 유지 + 우리 값 채우기
            let mut root_meta: Map<String, Value> = Map::new();
            if index_path.is_file() {
                let (existing, _, _) = split_frontmatter(&read_text(&index_path)?);
                if let Some(existing) = existing {
                    root_meta = existing;
                }
            }
            root_meta.insert("okf_version".to_string(), json!(profile.okf_version));
            let defaults = [
                ("title", bundle_info.title.clone()),
                ("description", bundle_info.description.clone()),
                ("license", bundle_info.license.clone()),
            ];
            for (key, value) in defaults {
                if !root_meta.contains_key(key) {
                    root_meta.insert(key.to_string(), json!(value));
                }
            }
            dump_frontmatter_text(&root_meta, &body)
        } else {
            format!("{}\n", body.trim_matches('\n')) // 하위 index.md 는 앞머리 없음 (§8)
        };
        if write_text(&index_path, &text)? {
            written += 1;
        }
    }
    Ok(written)
}

//------------------------------------------------------------------
// index.md 본문 짜기
//------------------------------------------------------------------
fn render_index_body(folder: &str, children: &FolderChildren, kinds: &KindTable, profile: &FormatProfile) -> String {
    let mut sections: Vec<String> = Vec::new();
    let index_name = profile.reserved_files.index.name.clone();

    // 하위 폴더 — 문서 판 폴더는 같은 이름의 문서 개념이 이미 목록에 있으니 '단위 폴더' 로 짧게
    let concept_paths: BTreeSet<String> = children.concepts.iter().map(|concept| concept.rel_path.clone()).collect();
    let mut folder_lines: Vec<String> = Vec::new();
    for child in &children.folders {
        let child_name = child.rsplit('/').next().unwrap_or("").to_string();
        let description = if folder.is_empty() {
            kinds.folder_description(&child_name)
        } else if concept_paths.contains(&format!("{}.md", child)) {
            format!("{} 의 조항 · 절", child_name)
        } else {
            String::new()
        };
        let mut line = format!("* [{}](<{}/{}>)", child_name, child_name, index_name);
        if !description.is_empty() {
            line.push_str(&format!(" - {}", description));
        }
        folder_lines.push(line);
    }
    if !folder_lines.is_empty() {
        sections.push(format!("# 하위 폴더\n\n{}", folder_lines.join("\n")));
    }

    // 개념 — type 별로 묶음 (type 이름순, 그 안은 경로순)
    let mut by_type: BTreeMap<String, Vec<&Concept>> = BTreeMap::new();
    for concept in &children.concepts {
        by_type.entry(concept.type_name().trim().to_string()).or_default().push(concept);
    }
    for (type_name, concepts) in by_type.iter_mut() {
        concepts.sort_by(|left, right| left.rel_path.cmp(&right.rel_path));
        let mut lines: Vec<String> = Vec::new();
        for concept in concepts.iter() {
            let file_name = concept.rel_path.rsplit('/').next().unwrap_or("");
            let mut line = format!("* [{}](<{}>)", concept.title(), file_name);
            let description = concept.description();
            if !description.is_empty() {
                line.push_str(&format!(" - {}", description));
            }
            if concept.status(profile) == "deprecated" {
                line.push_str(" (옛 판)");
            }
            lines.push(line);
        }
        sections.push(format!("# {}\n\n{}", type_name, lines.join("\n")));
    }
    if sections.is_empty() {
        sections.push("# 목록\n\n(비어 있음)".to_string());
    }
    sections.join("\n\n")
}

//------------------------------------------------------------------
// [bong][2026-12-10] 루트 index.md 의 주제별 묶음 (문서 개념의 x-…-domain 으로 묶음, 주제 이름순)
// -out: String = '# 주제\n\n## 복리후생\n\n* [경조사지원규정](<regulations/…md>) …' (주제가 없으면 '')
//------------------------------------------------------------------
fn render_domain_section(bundle: &crate::model::Bundle, host: &HostOptions) -> String {
    let domain_key = host.ext("domain");
    let mut by_domain: BTreeMap<String, Vec<&Concept>> = BTreeMap::new();
    for concept in &bundle.concepts {
        let domain = value_text(concept.meta.get(&domain_key));
        if domain.trim().is_empty() {
            continue;
        }
        by_domain.entry(domain.trim().to_string()).or_default().push(concept);
    }
    if by_domain.is_empty() {
        return String::new();
    }
    let mut parts: Vec<String> = vec!["# 주제".to_string()];
    for (domain, concepts) in by_domain.iter_mut() {
        concepts.sort_by(|left, right| left.rel_path.cmp(&right.rel_path));
        let mut lines: Vec<String> = Vec::new();
        for concept in concepts.iter() {
            let mut line = format!("* [{}](<{}>)", concept.title(), concept.rel_path);
            if value_text(concept.meta.get("status")) == "deprecated" {
                line.push_str(" (옛 판)");
            }
            lines.push(line);
        }
        parts.push(format!("## {}\n\n{}", domain, lines.join("\n")));
    }
    parts.join("\n\n")
}

//------------------------------------------------------------------
// log.md 에 오늘 기록 더하기 (§9 : 앞머리 없음, ## YYYY-MM-DD, 최근이 위)
// -in : date = '2026-12-10', lines = ['**생성**: …', ...]
//------------------------------------------------------------------
pub fn append_log(root: &Path, date: &str, lines: &[String], profile: &FormatProfile) -> Result<(), String> {
    if lines.is_empty() {
        return Ok(());
    }
    let log_path = root.join(&profile.reserved_files.log.name);
    let title = profile.reserved_files.log.title.clone();
    let mut entry_lines: Vec<String> = Vec::new();
    for line in lines {
        entry_lines.push(format!("* {}", line)); // 기록 줄마다 '* ' 붙임
    }
    let entries_text = entry_lines.join("\n");

    //-------------------------------------------------------------------
    if !log_path.is_file() {
        write_text(&log_path, &format!("{}\n\n## {}\n\n{}\n", title, date, entries_text))?; // 처음
        return Ok(());
    }
    //-------------------------------------------------------------------
    let text = read_text(&log_path)?;
    let today_heading = format!("## {}", date);
    let new_text = match text.find("\n## ") {
        Some(position) if text[position + 1..].starts_with(&today_heading) => {
            // 맨 위가 오늘이면 그 제목 바로 아래에 끼워 넣음
            let insert_at = position + 1 + today_heading.len();
            format!("{}\n\n{}{}", &text[..insert_at], entries_text, &text[insert_at..])
        }
        Some(position) => format!("{}\n\n{}\n\n{}\n{}", &text[..position], today_heading, entries_text, &text[position..]),
        None => format!("{}\n\n{}\n\n{}\n", text.trim_end_matches('\n'), today_heading, entries_text),
    };
    write_text(&log_path, &new_text.replace("\n\n\n", "\n\n"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footnote_insert() {
        let body = "# 개요\n\n본문\n\n[^s1]: 원본";
        assert_eq!(insert_before_footnotes(body, "# 판\n\n* a"), "# 개요\n\n본문\n\n# 판\n\n* a\n\n[^s1]: 원본");
        assert_eq!(insert_before_footnotes("본문\n", "# 판"), "본문\n\n# 판");
    }
}
