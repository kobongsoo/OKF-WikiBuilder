//----------------------------------------------------------------------
// 규칙 판정기 (plan.mode = rule, 또는 LLM 계획이 실패했을 때) — okf_gen.structure.build_document_structure 를 옮김
// - 문서 종류 : 파일 이름 낱말 + 제N조 제목 유무로 정한다 (regulation · manual · casebook)
// - 단위 : 제목 수준으로 끊고, 매뉴얼이면서 사례 표시가 많으면 사례 하나를 단위 하나로
// - 시행일 : 파일 이름 → 없으면 부칙의 가장 늦은 날짜 (규정만)
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let document = build_document_structure_rule(&source, &parse_result, &kinds);
//--------------------------------------------------------------------------------

use serde_json::{Map, Value};

use crate::kinds::KindTable;
use crate::sources::{looks_like_manual, looks_like_regulation, parse_source_name, SourceFile};
use crate::structure::{
    clean_text, finish_units, latest_date_in, split_into_case_units, split_into_units, Block, DocumentStructure,
};
use crate::text::make_slug;

//------------------------------------------------------------------
// 파싱 결과에서 블록 목록 꺼내기
//------------------------------------------------------------------
pub fn blocks_of(parse_result: &Map<String, Value>) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    if let Some(Value::Array(list)) = parse_result.get("blocks") {
        for item in list {
            if let Value::Object(block) = item {
                blocks.push(block.clone());
            }
        }
    }
    blocks
}

//------------------------------------------------------------------
// 파일 이름에서 확장자 뺀 이름 (Python os.path.splitext(...)[0])
//------------------------------------------------------------------
pub fn file_stem(file_name: &str) -> String {
    match file_name.rfind('.') {
        Some(position) if position > 0 => file_name[..position].to_string(),
        _ => file_name.to_string(),
    }
}

//------------------------------------------------------------------
// 문서 껍데기 만들기 (이름 · 시행일 · 파싱 정보) — 규칙 · 계획 둘 다 씀
//------------------------------------------------------------------
pub fn new_document(source: &SourceFile, parse_result: &Map<String, Value>, kinds: &KindTable) -> DocumentStructure {
    let (name, _) = parse_source_name(&source.file_name);
    let parse_format = match parse_result.get("format") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    };
    let page_count = match parse_result.get("pages") {
        Some(Value::Number(number)) => number.as_i64(),
        _ => None,
    };
    let parser_version = match parse_result.get("parser_version") {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    };
    let default_kind = kinds.rule_kind("manual");
    DocumentStructure {
        source: source.clone(),
        name,
        effective_date: String::new(),
        kind: default_kind.clone(),
        spec: kinds.spec(&default_kind),
        domain: String::new(),
        units: Vec::new(),
        parse_title: clean_text(parse_result.get("title")),
        parse_format,
        page_count,
        parser_version,
        doc_slug: String::new(),
        reference_slug: make_slug(&file_stem(&source.file_name)),
        warnings: Vec::new(),
        plan_source: "rule".to_string(),
        unit_marker: "heading_level".to_string(),
    }
}

//------------------------------------------------------------------
// 시행일 정하고 문서 파일 이름 짓기 (규정류인데 파일 이름에 날짜가 없으면 부칙에서)
//------------------------------------------------------------------
pub fn settle_date_and_slug(document: &mut DocumentStructure, file_date: &str) {
    let mut effective_date = file_date.to_string();
    if effective_date.is_empty() && document.spec.versioned {
        let mut addendum_text = String::new();
        for unit in &document.units {
            if unit.title.replace(' ', "").contains("부칙") {
                addendum_text.push(' ');
                addendum_text.push_str(&unit.text);
            }
        }
        effective_date = latest_date_in(&addendum_text);
        if !effective_date.is_empty() {
            document.warnings.push(format!("시행일을 부칙에서 뽑음: {}", effective_date));
        } else {
            document.warnings.push("시행일을 찾지 못함 — 파일 이름에 날짜를 넣거나 검토 필요".to_string());
        }
    }
    document.effective_date = effective_date.clone();
    if effective_date.is_empty() {
        document.doc_slug = make_slug(&document.name);
    } else {
        document.doc_slug = make_slug(&format!("{}@{}", document.name, effective_date));
    }
}

//------------------------------------------------------------------
// 규칙으로 문서 구조 만들기
// -in : source = 원본 파일 (sha256 채운 것), parse_result = sdp 결과, kinds = 종류 표
// -out: DocumentStructure
//------------------------------------------------------------------
pub fn build_document_structure_rule(source: &SourceFile, parse_result: &Map<String, Value>, kinds: &KindTable) -> DocumentStructure {
    let mut document = new_document(source, parse_result, kinds);
    let (_, file_date) = parse_source_name(&source.file_name);
    let name = document.name.clone();
    let is_manual_name = looks_like_manual(&name);

    // 1) 단위 나누기 (매뉴얼류 이름이면 문단 조문 승격을 하지 않음)
    let blocks = blocks_of(parse_result);
    let (mut units, unit_level, has_articles) = split_into_units(&blocks, !is_manual_name);

    // 2) 매뉴얼 중 사례집이면 사례 하나를 단위 하나로
    let mut is_casebook = false;
    if is_manual_name {
        if let Some(case_units) = split_into_case_units(&blocks) {
            document.warnings.push(format!("사례집으로 보고 사례 단위로 나눔: 절 {}개", case_units.len()));
            units = case_units;
            is_casebook = true;
        }
    }
    finish_units(&mut units);
    document.units = units;

    // 3) 종류 — 제N조 제목이 있거나 이름이 규정류면 규정
    // => 이름이 매뉴얼 · 사례집류면 제N조 제목(법 조문 인용)이 있어도 매뉴얼
    let is_regulation_by_name = looks_like_regulation(&name);
    let is_regulation_by_articles = has_articles && !is_manual_name;
    let kind = if is_regulation_by_name || is_regulation_by_articles {
        kinds.rule_kind("regulation")
    } else if is_casebook {
        kinds.rule_kind("casebook")
    } else {
        kinds.rule_kind("manual")
    };
    document.spec = kinds.spec(&kind);
    document.kind = kind;
    // [bong][2026-12-10] 잠금 파일 · 결과에 남길 단위 표시 이름 (꼴 모음 이름과 같게)
    if is_casebook {
        document.unit_marker = "case".to_string();
    } else if has_articles {
        document.unit_marker = "article".to_string();
    } else if let Some(level) = unit_level {
        document.unit_marker = format!("heading_level:{}", level);
    } else {
        document.unit_marker = "whole".to_string();
    }

    // 4) 시행일 · 파일 이름
    settle_date_and_slug(&mut document, &file_date);
    document
}
