//----------------------------------------------------------------------
// 원본 파일 목록 · 파일 이름에서 문서 이름과 시행일 뽑기 (okf_gen.sources 를 옮김)
// - 파일 이름 꼴 (실제 예)
//   '03.경조사지원규정_12.01.01.doc'            → 경조사지원규정 @ 2012-01-01
//   '38_취업규칙(모코엠시스)(101102).doc'         → 취업규칙(모코엠시스) @ 2010-11-02
//   '감사규정(2023.08.28. 개정).pdf'             → 감사규정 @ 2023-08-28
//   '복지후생규정 시행세칙(2024.11.19.)개정.pdf'  → 복지후생규정 시행세칙 @ 2024-11-19
// - 규칙 판정기(plan.mode=rule)의 이름 낱말 목록도 여기 있다
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let (name, date) = parse_source_name("03.경조사지원규정_12.01.01.doc");   // ("경조사지원규정", "2012-01-01")
// let files = list_source_files(&[PathBuf::from("/…/회사문서")], None, &[])?;
//--------------------------------------------------------------------------------

use chrono::NaiveDate;
use once_cell::sync::Lazy;
use regex::Regex;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::text::{nfc, py_strip};

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
pub const SUPPORTED_EXTENSIONS: &[&str] = &[".pdf", ".doc", ".docx", ".hwp", ".hwpx", ".pptx", ".xlsx", ".txt", ".md"];
pub const MANUAL_WORDS: &[&str] = &["사례집", "매뉴얼", "보고서", "Q&A", "가이드", "안내서", "교재"]; // 이름에 있으면 매뉴얼류
pub const REGULATION_WORDS: &[&str] = &["규정", "지침", "제도", "규칙", "세칙", "지원", "축하금", "대출", "운영기준"]; // 규정류
const TWO_DIGIT_YEAR_PIVOT: i32 = 50; // 두 자리 연도 : 50 미만이면 20xx, 이상이면 19xx

// 파일 이름 날짜 꼴 (앞에서부터 먼저 맞는 것 하나만 씀) — (종류, 정규식)
static DATE_PATTERNS: Lazy<Vec<(&'static str, Regex)>> = Lazy::new(|| {
    vec![
        ("yyyy", Regex::new(r"\((\d{4})\.\s*(\d{1,2})\.\s*(\d{1,2})\.?[^)]*\)").unwrap()), // (2023.08.28. 개정)
        ("yy", Regex::new(r"_(\d{2})\.(\d{2})\.(\d{2})$").unwrap()),                     // _12.01.01
        ("yy", Regex::new(r"\((\d{2})\.(\d{2})\.(\d{2})[^)]*\)").unwrap()),               // (20.09.10 변경신고)
        ("yymmdd", Regex::new(r"\((\d{2})(\d{2})(\d{2})\)").unwrap()),                    // (101102)
    ]
});
static LEADING_NUMBER: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\d+(?:[._\-]\d+)*[._\-]\s*").unwrap()); // '03.' · '4-1_'
static TAIL_BRACKET_NUMBER: Lazy<Regex> = Lazy::new(|| Regex::new(r"\[\d+\]$").unwrap()); // '[1]'
static TAIL_COPY_MARK: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s\(\d\)$").unwrap()); // ' (1)' 복사본 표시
static TAIL_REVISION: Lazy<Regex> = Lazy::new(|| Regex::new(r"(개정|제정)$").unwrap()); // 끝의 '개정' · '제정'

//------------------------------------------------------------------
// 원본 파일 하나
//------------------------------------------------------------------
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub abs_path: PathBuf,  // 절대경로
    pub rel_path: String,   // 기준 폴더 기준 경로 ('회사문서/03.경조사….doc', NFC)
    pub file_name: String,  // 파일 이름 (NFC)
    pub sha256: String,     // 내용 지문 (나중에 채움)
}

//------------------------------------------------------------------
// 두 자리 연도를 네 자리로 ('12' → 2012)
//------------------------------------------------------------------
fn expand_year(two_digit: &str) -> i32 {
    let year: i32 = two_digit.parse().unwrap_or(0);
    if year < TWO_DIGIT_YEAR_PIVOT {
        return 2000 + year;
    }
    1900 + year
}

//------------------------------------------------------------------
// 연 · 월 · 일 숫자가 실제 날짜인지 보고 ISO 글로
// -out: String = '2012-01-01', 날짜가 아니면 ''
//------------------------------------------------------------------
pub fn make_iso_date(year: i32, month: u32, day: u32) -> String {
    match NaiveDate::from_ymd_opt(year, month, day) {
        Some(date) if year >= 1 => date.format("%Y-%m-%d").to_string(),
        _ => String::new(),
    }
}

//------------------------------------------------------------------
// 파일 이름에서 문서 이름 · 시행일 뽑기
// -in : file_name = '03.경조사지원규정_12.01.01.doc'
// -out: (name:String = '경조사지원규정', effective_date:String = '2012-01-01' (못 찾으면 ''))
//------------------------------------------------------------------
pub fn parse_source_name(file_name: &str) -> (String, String) {
    // 확장자 뺀 이름 (Python os.path.splitext — 마지막 '.' 뒤, 이름 앞 '.' 은 확장자가 아님)
    let base = file_name.rsplit('/').next().unwrap_or(file_name);
    let stem_raw = match base.rfind('.') {
        Some(position) if position > 0 => &base[..position],
        _ => base,
    };
    let mut stem = py_strip(&nfc(stem_raw)).to_string();
    let mut effective_date = String::new();

    // 1) 날짜 꼴 찾기 — 찾으면 그 부분을 이름에서 지움
    for (kind, pattern) in DATE_PATTERNS.iter() {
        let captures = match pattern.captures(&stem) {
            Some(captures) => captures,
            None => continue,
        };
        let first = captures.get(1).unwrap().as_str();
        let second: u32 = captures.get(2).unwrap().as_str().parse().unwrap_or(0);
        let third: u32 = captures.get(3).unwrap().as_str().parse().unwrap_or(0);
        //-------------------------------------------------------------------
        let candidate = if *kind == "yyyy" {
            make_iso_date(first.parse().unwrap_or(0), second, third)
        }
        //-------------------------------------------------------------------
        else {
            make_iso_date(expand_year(first), second, third) // yy · yymmdd 는 두 자리 연도
        };
        //-------------------------------------------------------------------
        if candidate.is_empty() {
            continue; // 13월 같은 엉터리면 다음 꼴
        }
        effective_date = candidate;
        let whole = captures.get(0).unwrap();
        let joined = format!("{}{}", &stem[..whole.start()], &stem[whole.end()..]);
        stem = py_strip(&joined).to_string();
        break;
    }

    // 2) 앞 번호 지우기 ('03.' · '07_' · '4-1_' — 숫자 뒤에 구분자가 있을 때만)
    let mut name = LEADING_NUMBER.replace(&stem, "").to_string();

    // 3) 뒤 꼬리 지우기
    name = py_strip(&TAIL_BRACKET_NUMBER.replace(&name, "")).to_string();
    name = py_strip(&TAIL_COPY_MARK.replace(&name, "")).to_string();
    name = py_strip(&TAIL_REVISION.replace(&name, "")).to_string();
    name = name.trim_matches(|ch: char| ch == '_' || ch == '-' || ch == ' ' || ch == '.').to_string();

    if name.is_empty() {
        name = stem; // 다 지워졌으면 원래 이름
    }
    (name, effective_date)
}

//------------------------------------------------------------------
// 이름만 보고 규정류인지 (규칙 판정기)
//------------------------------------------------------------------
pub fn looks_like_regulation(name: &str) -> bool {
    REGULATION_WORDS.iter().any(|word| name.contains(word))
}

//------------------------------------------------------------------
// 이름만 보고 매뉴얼 · 사례집류인지 (규칙 판정기)
//------------------------------------------------------------------
pub fn looks_like_manual(name: &str) -> bool {
    MANUAL_WORDS.iter().any(|word| name.contains(word))
}

//------------------------------------------------------------------
// 파일 내용 지문
// -in : path = 원본 파일
// -out: Ok(sha256 16진수)
//------------------------------------------------------------------
pub fn file_sha256(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) => return Err(format!("{}: {}", path.display(), error)),
    };
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024]; // 1MB 씩
    loop {
        let read_count = match file.read(&mut buffer) {
            Ok(count) => count,
            Err(error) => return Err(format!("{}: {}", path.display(), error)),
        };
        if read_count == 0 {
            break;
        }
        hasher.update(&buffer[..read_count]);
    }
    let digest = hasher.finalize();
    let mut hex = String::new();
    for byte in digest.iter() {
        hex.push_str(&format!("{:02x}", byte));
    }
    Ok(hex)
}

//------------------------------------------------------------------
// 폴더 하나를 os.walk 순서로 훑기 (폴더 안 파일 이름순 → 하위 폴더 이름순)
//------------------------------------------------------------------
fn walk_source_folder(folder: &Path, found: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    let mut file_names: Vec<String> = Vec::new();
    let mut folder_names: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let is_dir = entry.file_type().map(|file_type| file_type.is_dir()).unwrap_or(false);
        if is_dir {
            folder_names.push(name);
        } else {
            file_names.push(name);
        }
    }
    file_names.sort();
    folder_names.sort();
    for name in file_names {
        found.push(folder.join(name));
    }
    for name in folder_names {
        walk_source_folder(&folder.join(name), found);
    }
}

//------------------------------------------------------------------
// 원본 파일 목록 (여러 원본 폴더, 하위 폴더 포함)
// -in : src_dirs = ['/…/dataset/회사문서', '/…/dataset/회사문서_새판']
// -option : source_root = rel_path 기준 폴더 (default=None → 각 원본 폴더의 부모 → '회사문서/x.doc')
// -option : file_filters = 이 글들 중 하나가 파일 이름에 있는 것만 (빈 목록이면 전부)
// -out: Ok((files, missing_dirs))
//------------------------------------------------------------------
pub fn list_source_files(
    src_dirs: &[PathBuf],
    source_root: Option<&Path>,
    file_filters: &[String],
) -> Result<(Vec<SourceFile>, Vec<String>), String> {
    let mut files: Vec<SourceFile> = Vec::new();
    let mut missing_dirs: Vec<String> = Vec::new();
    for src_dir in src_dirs {
        if !src_dir.is_dir() {
            missing_dirs.push(src_dir.display().to_string());
            continue;
        }
        // rel_path 기준 폴더
        let base: PathBuf = match source_root {
            Some(root) => root.to_path_buf(),
            None => src_dir.parent().map(|parent| parent.to_path_buf()).unwrap_or_else(|| src_dir.clone()),
        };
        let mut found: Vec<PathBuf> = Vec::new();
        walk_source_folder(src_dir, &mut found);
        for abs_path in found {
            let file_name_raw = abs_path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
            // 숨김 파일 · 오피스 임시 파일 건너뜀
            if file_name_raw.starts_with('.') || file_name_raw.starts_with("~$") {
                continue;
            }
            let extension = match file_name_raw.rfind('.') {
                Some(position) if position > 0 => file_name_raw[position..].to_lowercase(),
                _ => String::new(),
            };
            if !SUPPORTED_EXTENSIONS.contains(&extension.as_str()) {
                continue; // 지원하지 않는 형식
            }
            let file_name = nfc(&file_name_raw);
            // 시험용 이름 거르기
            if !file_filters.is_empty() {
                let is_selected = file_filters.iter().any(|filter| file_name.contains(&nfc(filter)));
                if !is_selected {
                    continue;
                }
            }
            let relative = abs_path.strip_prefix(&base).unwrap_or(&abs_path);
            let rel_path = nfc(&relative.to_string_lossy().replace('\\', "/"));
            files.push(SourceFile { abs_path, rel_path, file_name, sha256: String::new() });
        }
    }
    Ok((files, missing_dirs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_dates() {
        assert_eq!(parse_source_name("03.경조사지원규정_12.01.01.doc"), ("경조사지원규정".into(), "2012-01-01".into()));
        assert_eq!(parse_source_name("38_취업규칙(모코엠시스)(101102).doc"), ("취업규칙(모코엠시스)".into(), "2010-11-02".into()));
        assert_eq!(parse_source_name("38_취업규칙(모코엠시스)(20.09.10 변경신고).doc"), ("취업규칙(모코엠시스)".into(), "2020-09-10".into()));
        assert_eq!(parse_source_name("감사규정(2023.08.28. 개정).pdf"), ("감사규정".into(), "2023-08-28".into()));
        assert_eq!(parse_source_name("복지후생규정 시행세칙(2024.11.19.)개정.pdf"), ("복지후생규정 시행세칙".into(), "2024-11-19".into()));
        assert_eq!(parse_source_name("2024년 계획.pdf"), ("2024년 계획".into(), "".into()));
    }
}
