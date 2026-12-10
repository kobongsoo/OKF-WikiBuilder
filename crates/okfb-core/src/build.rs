//----------------------------------------------------------------------
// 번들 만들기 전체 흐름 (설계서 2.2 ①~⑩)
//   ① 원본 모으기 → ② 파싱(sdp, 캐시) → ③④ 계획(규칙 · LLM · 잠금) → ⑤ 구조(규칙)
//   → ⑥ 판 잇기 → ⑦ 요약 개념(LLM + 인용 검사) → ⑧ 쓰기 · index · log → ⑨ 검사 → ⑩ git(선택)
// - 파싱 · LLM 결과는 캐시라 다시 만들어도 빠르다. 내용이 같은 파일은 쓰지 않는다 (generated.at 유지)
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let builder = Builder::open(&Options::from_json(options_text)?)?;
// let report = builder.build(&[src_dir], &out_dir, &CallOptions::from_json(call_text)?, &mut |event| {})?;
//--------------------------------------------------------------------------------

use chrono::{FixedOffset, Utc};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::finalize::{append_log, link_versions, prepare_bundle_files, write_indexes};
use crate::format::FormatProfile;
use crate::kinds::KindTable;
use crate::options::{CallOptions, Options};
use crate::rule::build_document_structure_rule;
use crate::sdp::SourceParser;
use crate::sources::{file_sha256, list_source_files, SourceFile};
use crate::structure::{render_structure_concepts, ConceptDraft, DocumentStructure, RenderContext};
use crate::text::take_chars;
use crate::validate::validate_bundle;
use crate::concepts::{generate_summary_concepts, SummarySettings, PROMPT_VERSION};
use crate::llm::{HttpLlm, LlmBackend};
use crate::text::sha256_hex;
use crate::writer::ConceptWriter;
use crate::domains::load_domains;
use crate::git::commit_bundle;
use crate::lock::{LockEntry, LockFile};
use crate::options::DomainList;
use crate::plan::{apply_plan, plan_document, plan_from_document, plan_from_lock, PlanSettings, PLAN_PROMPT_VERSION};
use crate::profile::{build_profile, PROFILE_VERSION};

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
const KOREA_OFFSET_SECONDS: i32 = 9 * 3600; // 시각은 +09:00 으로 적는다 (Python now_iso 와 같게)
const MAX_LOG_REMOVED: usize = 20; // log.md 에 적는 삭제 경로 수 상한
const MAX_LOG_ERROR_CHARS: usize = 120; // log.md 에 적는 오류 글 길이 상한

//------------------------------------------------------------------
// 지금 시각 ('2026-12-10T10:00:00+09:00')
//------------------------------------------------------------------
pub fn now_iso() -> String {
    let offset = FixedOffset::east_opt(KOREA_OFFSET_SECONDS).unwrap();
    Utc::now().with_timezone(&offset).format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

//------------------------------------------------------------------
// 진행 알림 하나 (호스트 콜백으로 감)
//------------------------------------------------------------------
pub type ProgressFn<'a> = dyn FnMut(&Value) -> bool + 'a; // false 를 돌려주면 취소

//------------------------------------------------------------------
// 요약 개념 단계 (concepts.rs) 가 돌려주는 것
//------------------------------------------------------------------
#[derive(Debug, Default)]
pub struct SummaryOutput {
    pub concepts: Vec<ConceptDraft>, // 요약 개념들
    pub report: Map<String, Value>,  // 통과 · 버림 수 등
}

//######################################################################################################
// 빌더 (핸들 하나)
//######################################################################################################
pub struct Builder {
    pub options: Options,          // 열기 옵션
    pub profile: FormatProfile,    // 형식 프로필
    pub kinds: KindTable,          // 문서 종류 표
}

impl Builder {
    //------------------------------------------------------------------
    // 열기 => 형식 프로필 · 종류 표를 읽어 둔다 (sdp · LLM 은 처음 필요할 때)
    //------------------------------------------------------------------
    pub fn open(options: &Options) -> Result<Builder, String> {
        let profile_text = if options.format.profile.is_empty() {
            None
        } else {
            match std::fs::read_to_string(&options.format.profile) {
                Ok(text) => Some(text),
                Err(error) => return Err(format!("형식 프로필을 읽을 수 없음 {}: {}", options.format.profile, error)),
            }
        };
        let profile = FormatProfile::load(Some(&options.format.okf_version), profile_text.as_deref())?;
        let kinds = KindTable::load(&options.kinds)?;
        // [bong][2026-12-10] 주제 목록 · 계획 모드는 열 때 미리 확인 (잘못되면 빌드 전에 EINVAL)
        load_domains(&options.bundle.domains).map_err(|error| format!("주제 목록 옵션 오류: {}", error))?;
        if !["llm", "rule", "locked"].contains(&options.plan.mode.as_str()) {
            return Err(format!("plan.mode 는 llm | rule | locked 중 하나: {}", options.plan.mode));
        }
        Ok(Builder { options: options.clone(), profile, kinds })
    }

    //------------------------------------------------------------------
    // sdp 라이브러리 경로 (옵션 → 환경변수 OKFB_SDP_LIB)
    //------------------------------------------------------------------
    fn sdp_lib_path(&self) -> Option<PathBuf> {
        if !self.options.sdp.lib.is_empty() {
            return Some(PathBuf::from(&self.options.sdp.lib));
        }
        match std::env::var("OKFB_SDP_LIB") {
            Ok(path) if !path.is_empty() => Some(PathBuf::from(path)),
            _ => None,
        }
    }

    //------------------------------------------------------------------
    // sdp 열기 옵션 (null 이면 OCR 켬 · inline — Python 기준과 같게)
    //------------------------------------------------------------------
    fn sdp_open_options(&self) -> Value {
        if self.options.sdp.options.is_null() {
            return json!({"ocr": {"enabled": true, "mode": "inline"}});
        }
        self.options.sdp.options.clone()
    }

    //------------------------------------------------------------------
    // 캐시 폴더 (옵션이 비면 '<번들>/.okf-cache')
    //------------------------------------------------------------------
    pub fn cache_root(&self, out_dir: &Path) -> PathBuf {
        if self.options.cache_dir.is_empty() {
            return out_dir.join(".okf-cache");
        }
        PathBuf::from(&self.options.cache_dir)
    }

    //------------------------------------------------------------------
    // 요약 단계 설정 (프롬프트 파일이 있으면 그 글, 판은 글의 지문으로)
    //------------------------------------------------------------------
    pub fn summary_settings(&self) -> Result<SummarySettings<'_>, String> {
        let mut prompt_text = String::new();
        let mut prompt_version = PROMPT_VERSION.to_string();
        if !self.options.prompts.summary.is_empty() {
            prompt_text = std::fs::read_to_string(&self.options.prompts.summary)
                .map_err(|error| format!("요약 프롬프트를 읽을 수 없음 {}: {}", self.options.prompts.summary, error))?;
            prompt_version = format!("{}-{}", PROMPT_VERSION, &sha256_hex(prompt_text.as_bytes())[..8]);
        }
        Ok(SummarySettings {
            kinds: &self.kinds,
            host: &self.options.host,
            summary: &self.options.summary,
            prompt_text,
            prompt_version,
        })
    }

    //------------------------------------------------------------------
    // 계획 단계 설정 (프롬프트 파일이 있으면 그 글, 판은 글의 지문으로)
    //------------------------------------------------------------------
    pub fn plan_settings<'a>(&'a self, domains: Option<&'a DomainList>) -> Result<PlanSettings<'a>, String> {
        let mut prompt_text = String::new();
        let mut prompt_version = PLAN_PROMPT_VERSION.to_string();
        if !self.options.prompts.plan.is_empty() {
            prompt_text = std::fs::read_to_string(&self.options.prompts.plan)
                .map_err(|error| format!("계획 프롬프트를 읽을 수 없음 {}: {}", self.options.prompts.plan, error))?;
            prompt_version = format!("{}-{}", PLAN_PROMPT_VERSION, &sha256_hex(prompt_text.as_bytes())[..8]);
        }
        prompt_version = format!("{}-{}", prompt_version, PROFILE_VERSION);
        Ok(PlanSettings { kinds: &self.kinds, domains, options: &self.options.plan, prompt_text, prompt_version })
    }

    //------------------------------------------------------------------
    // ①②③④⑤ 원본 모으기 · 파싱 · 요약표 · 계획 · 구조 (계획 미리보기 · 빌드가 같이 씀)
    // -in : backend = 계획에 쓸 LLM (plan.mode 가 rule 이면 부르지 않음)
    // -out: Ok(Collected)
    //------------------------------------------------------------------
    pub fn collect_documents(
        &self,
        src_dirs: &[PathBuf],
        out_dir: &Path,
        call: &CallOptions,
        backend: &mut dyn LlmBackend,
        progress: &mut ProgressFn,
    ) -> Result<Collected, String> {
        // 1) 원본 목록
        let source_root = if call.source_root.is_empty() { None } else { Some(Path::new(&call.source_root)) };
        let (mut sources, missing_dirs) = list_source_files(src_dirs, source_root, &call.files)?;
        if !missing_dirs.is_empty() {
            return Err(format!("원본 폴더 없음: {}", missing_dirs.join(", ")));
        }
        if sources.is_empty() {
            return Err("원본 파일이 없음".to_string());
        }

        // 2) 계획 준비 — 모드 · 잠금 파일 · 주제 목록
        let mode = self.options.plan.mode.as_str();
        if !["llm", "rule", "locked"].contains(&mode) {
            return Err(format!("plan.mode 는 llm | rule | locked 중 하나: {}", mode));
        }
        let uses_lock = mode != "rule";
        let old_lock = if uses_lock { LockFile::load(out_dir)? } else { LockFile::default() };
        let mut new_lock = LockFile { kinds: self.kinds.name.clone(), ..LockFile::default() };
        let domains = load_domains(&self.options.bundle.domains)?;
        let domain_print = domains.as_ref().map(|list| list.fingerprint()).unwrap_or_default();
        let plan_settings = self.plan_settings(domains.as_ref())?;
        let plan_cache_dir = self.cache_root(out_dir).join("plan");
        let model_label = if self.options.llm.label.is_empty() { backend.model_name() } else { self.options.llm.label.clone() };

        // 3) 파싱 · 계획 · 구조
        let cache_dir = self.cache_root(out_dir).join("parse");
        let mut parser = SourceParser::new(self.sdp_lib_path(), self.sdp_open_options(), cache_dir, &self.options.sdp.min_version);
        let mut collected = Collected::default();
        let mut seen_doc_paths: BTreeMap<String, String> = BTreeMap::new(); // 문서 경로 → 원본 (같은 판 중복 거르기)
        let total = sources.len();
        for (position, source) in sources.iter_mut().enumerate() {
            source.sha256 = file_sha256(&source.abs_path)?;
            let event = json!({"stage": "parse", "done": position, "total": total, "file": source.rel_path});
            if !progress(&event) {
                return Err("cancelled".to_string());
            }
            let parse_result = match parser.parse(&source.abs_path, &source.sha256) {
                Ok((result, _)) => result,
                Err(error) => {
                    collected.failed.push((source.rel_path.clone(), error));
                    continue;
                }
            };

            //==============================================================
            // ③④ 계획 고르기 (rule · lock · override · llm)
            //==============================================================
            let old_entry = old_lock.documents.get(&source.rel_path).cloned();
            // [bong][2026-12-10] "*" = 모든 문서 다시 계획 (종류 표 · 주제 목록을 고친 뒤)
            let wants_replan = call.replan.iter().any(|word| word == "*" || (!word.is_empty() && source.file_name.contains(word.as_str())));
            let mut document: Option<DocumentStructure> = None;
            let mut warnings: Vec<String> = Vec::new();
            //-------------------------------------------------------------------
            if mode == "rule" {
                document = Some(build_document_structure_rule(source, &parse_result, &self.kinds));
            }
            //-------------------------------------------------------------------
            else if let (Some(entry), false) = (&old_entry, wants_replan) {
                let is_override = entry.plan_source == "override";
                let is_same_file = entry.sha256 == source.sha256 && entry.plan_source != "rule";
                if is_override || is_same_file {
                    // 잠긴 계획 그대로 (LLM 을 부르지 않음)
                    match plan_from_lock(entry) {
                        Ok(mut plan) => {
                            if let Some(list) = &domains {
                                if !plan.domain.is_empty() && entry.domains != domain_print {
                                    match list.resolve(&plan.domain) {
                                        Some(resolved) => plan.domain = resolved,
                                        None => {
                                            warnings.push(format!("주제 '{}' 가 목록에서 빠져 '{}' 로 둠", plan.domain, list.fallback));
                                            plan.domain = list.fallback.clone();
                                        }
                                    }
                                }
                            }
                            let source_label = if is_override { "override" } else { "lock" };
                            document = Some(apply_plan(source, &parse_result, &plan, &self.kinds, source_label));
                        }
                        Err(error) => warnings.push(format!("잠긴 계획을 쓸 수 없음 ({}) — 다시 정함", error)),
                    }
                }
            }
            //-------------------------------------------------------------------
            if document.is_none() && mode == "locked" {
                document = Some(build_document_structure_rule(source, &parse_result, &self.kinds)); // CI : 새 문서는 규칙
            }
            //-------------------------------------------------------------------
            if document.is_none() {
                // LLM 에 묻기
                let event = json!({"stage": "plan", "done": position, "total": total, "file": source.rel_path});
                if !progress(&event) {
                    return Err("cancelled".to_string());
                }
                let card = build_profile(&source.file_name, &parse_result, &self.options.profile);
                let outcome = plan_document(backend, source, &parse_result, &card, &plan_settings, &plan_cache_dir, call.force_llm);
                collected.plan_calls += outcome.calls;
                warnings.extend(outcome.warnings.clone());
                match outcome.plan {
                    Some(mut plan) => {
                        // 내용이 바뀐 파일 : kind · 제목은 잠긴 값을 지킴 (id 고정)
                        if let (Some(entry), false) = (&old_entry, wants_replan) {
                            if entry.plan_source == "llm" && (entry.kind != plan.kind || entry.title != plan.title) {
                                warnings.push(format!(
                                    "새 계획({} · {})이 잠긴 값({} · {})과 달라 잠긴 값을 지킴 — 바꾸려면 replan",
                                    plan.kind, plan.title, entry.kind, entry.title
                                ));
                                plan.kind = entry.kind.clone();
                                plan.title = entry.title.clone();
                            }
                        }
                        document = Some(apply_plan(source, &parse_result, &plan, &self.kinds, "llm"));
                    }
                    None => {
                        let reason = outcome.reasons.join(" / ");
                        if self.options.llm.required && reason.starts_with("LLM 오류") {
                            return Err(format!("구조 계획 LLM 오류 ({}): {}", source.rel_path, reason));
                        }
                        warnings.push(format!("LLM 계획이 검사를 통과하지 못해 규칙으로 만듦: {}", reason));
                        document = Some(build_document_structure_rule(source, &parse_result, &self.kinds));
                    }
                }
            }
            let mut document = document.unwrap();
            document.warnings.extend(warnings);

            //==============================================================
            // 같은 판 중복 거르기 · 잠금 기록 · id 변경
            //==============================================================
            let doc_rel_path = document.doc_rel_path();
            if let Some(first_source) = seen_doc_paths.get(&doc_rel_path) {
                collected.skipped.push((source.rel_path.clone(), first_source.clone())); // 같은 이름 · 같은 시행일 (복사본 '(1)' 등)
                continue;
            }
            seen_doc_paths.insert(doc_rel_path.clone(), source.rel_path.clone());
            if uses_lock {
                let plan = plan_from_document(&document);
                let entry = LockEntry {
                    sha256: source.sha256.clone(),
                    kind: document.kind.clone(),
                    title: document.name.clone(),
                    slug: document.doc_slug.clone(),
                    doc: doc_rel_path.clone(),
                    effective_date: document.effective_date.clone(),
                    domain: document.domain.clone(),
                    domains: domain_print.clone(),
                    unit: document.unit_marker.clone(),
                    chapters: plan.chapters.iter().map(|marker| marker.name()).collect(),
                    summary: !document.spec.summary.is_empty(),
                    plan_source: if document.plan_source == "lock" { old_entry.as_ref().map(|entry| entry.plan_source.clone()).unwrap_or_default() } else { document.plan_source.clone() },
                    model: if document.plan_source == "llm" { model_label.clone() } else { old_entry.as_ref().map(|entry| entry.model.clone()).unwrap_or_default() },
                    prompt: if document.plan_source == "llm" { plan_settings.prompt_version.clone() } else { old_entry.as_ref().map(|entry| entry.prompt.clone()).unwrap_or_default() },
                    planned_at: if document.plan_source == "llm" || old_entry.is_none() { call_now(call) } else { old_entry.as_ref().map(|entry| entry.planned_at.clone()).unwrap_or_default() },
                };
                if let Some(old) = &old_entry {
                    if !old.doc.is_empty() && old.doc != doc_rel_path {
                        collected.id_changes.push((old.doc.clone(), doc_rel_path.clone()));
                    }
                }
                new_lock.documents.insert(source.rel_path.clone(), entry);
            }
            collected.documents.push(document);
        }
        // 이번에 다루지 않은 잠금 항목(원본을 골라 부분 실행)은 남겨 둠
        if uses_lock {
            for (rel_path, entry) in &old_lock.documents {
                let is_handled = sources.iter().any(|source| &source.rel_path == rel_path);
                if !is_handled && !call.files.is_empty() {
                    new_lock.documents.insert(rel_path.clone(), entry.clone());
                }
            }
            collected.lock = Some(new_lock);
        }
        collected.sources = sources;
        Ok(collected)
    }

    //------------------------------------------------------------------
    // 문서 하나의 요약표 (설계서 3.2 okfb_profile) — LLM 에 무엇이 들어가는지 볼 때
    // => 캐시 폴더 옵션이 있으면 거기, 없으면 임시 폴더에 파싱 결과를 둔다
    //------------------------------------------------------------------
    pub fn profile_file(&self, file_path: &Path) -> Result<Value, String> {
        let sha256 = file_sha256(file_path)?;
        let cache_dir = if self.options.cache_dir.is_empty() {
            std::env::temp_dir().join("okf-builder-cache").join("parse")
        } else {
            PathBuf::from(&self.options.cache_dir).join("parse")
        };
        let mut parser = SourceParser::new(self.sdp_lib_path(), self.sdp_open_options(), cache_dir, &self.options.sdp.min_version);
        let (parse_result, _) = parser.parse(file_path, &sha256)?;
        let file_name = file_path.file_name().map(|name| crate::text::nfc(&name.to_string_lossy())).unwrap_or_default();
        Ok(build_profile(&file_name, &parse_result, &self.options.profile))
    }

    //------------------------------------------------------------------
    // 쓸 수 있는 OKF 판 (설계서 3.2 okfb_formats)
    //------------------------------------------------------------------
    pub fn formats(&self) -> Value {
        let mut formats: Vec<Value> = Vec::new();
        for (version, _) in crate::format::BUILTIN_FORMATS {
            if let Ok(profile) = FormatProfile::load(Some(version), None) {
                formats.push(json!({"okf_version": profile.okf_version, "profile": "builtin", "adapter": profile.adapter}));
            }
        }
        if !self.options.format.profile.is_empty() {
            formats.push(json!({"okf_version": self.profile.okf_version, "profile": self.options.format.profile, "adapter": self.profile.adapter}));
        }
        json!({"formats": formats, "adapters": crate::format::KNOWN_ADAPTERS, "current": self.profile.okf_version})
    }

    //------------------------------------------------------------------
    // 계획만 (설계서 3.2 okfb_plan) — 파싱 · 요약표 · 구조 계획까지 하고 개념 파일은 쓰지 않음 (잠금 파일만)
    // => LLM 답은 계획 캐시에 남으므로 뒤이은 build 는 다시 묻지 않는다
    //------------------------------------------------------------------
    pub fn plan(
        &self,
        src_dirs: &[PathBuf],
        out_dir: &Path,
        call: &CallOptions,
        backend: Option<&mut dyn LlmBackend>,
        progress: &mut ProgressFn,
    ) -> Result<Value, String> {
        let start_time = Instant::now();
        let mut default_backend = HttpLlm::new(&self.options.llm);
        let backend: &mut dyn LlmBackend = match backend {
            Some(given) => given,
            None => &mut default_backend,
        };
        let collected = self.collect_documents(src_dirs, out_dir, call, backend, progress)?;
        // [bong][2026-12-10] 계획만 돌려도 잠금 파일은 남김 → 사람이 보고 plan_source 를 override 로 고친 뒤 build
        if let (Some(lock), false) = (&collected.lock, call.dry_run) {
            std::fs::create_dir_all(out_dir).map_err(|error| format!("번들 폴더를 만들 수 없음 {}: {}", out_dir.display(), error))?;
            lock.save(out_dir)?;
        }
        let documents_json: Vec<Value> = collected.documents.iter().map(document_json).collect();
        Ok(json!({
            "ok": true,
            "bundle": out_dir.display().to_string(),
            "plan_mode": self.options.plan.mode,
            "documents": documents_json,
            "failed": pairs_json(&collected.failed, "error"),
            "skipped": pairs_json(&collected.skipped, "same_as"),
            "id_changes": pairs_json(&collected.id_changes, "to"),
            "llm_calls": collected.plan_calls,
            "elapsed_sec": round_tenth(start_time.elapsed().as_secs_f64()),
        }))
    }

    //------------------------------------------------------------------
    // 번들 만들기
    // -in : src_dirs = 원본 폴더들, out_dir = 번들 폴더
    // -in : call = 호출 옵션, backend = LLM (None 이면 옵션의 HTTP 서버 — 캐시 · 잠금이 다 있으면 부르지 않음)
    // -out: Ok(결과 JSON)
    //------------------------------------------------------------------
    pub fn build(
        &self,
        src_dirs: &[PathBuf],
        out_dir: &Path,
        call: &CallOptions,
        backend: Option<&mut dyn LlmBackend>,
        progress: &mut ProgressFn,
    ) -> Result<Value, String> {
        let start_time = Instant::now();
        let mut timings = Map::new();
        let now = if call.now.is_empty() { now_iso() } else { call.now.clone() };
        let host = &self.options.host;
        let mut default_backend = HttpLlm::new(&self.options.llm);
        let backend: &mut dyn LlmBackend = match backend {
            Some(given) => given,
            None => &mut default_backend,
        };
        if !call.dry_run {
            prepare_bundle_files(out_dir, &self.kinds)?;
        }

        //==============================================================
        // ①②③④ 원본 · 파싱 · 요약표 · 계획 · 구조
        //==============================================================
        let mut stage_time = Instant::now();
        let collected = self.collect_documents(src_dirs, out_dir, call, backend, progress)?;
        let documents = &collected.documents;
        timings.insert("collect".into(), json!(round_tenth(stage_time.elapsed().as_secs_f64())));

        //==============================================================
        // ⑤ 구조 개념 짜기 + ⑥ 판 잇기
        //==============================================================
        stage_time = Instant::now();
        let context = RenderContext {
            host,
            chapter_folder: self.kinds.chapter_folder.clone(),
            chapter_min_units: self.options.chapter_index.min_units,
            sources_folder: self.kinds.sources.folder.clone(),
        };
        let mut structure_concepts: Vec<ConceptDraft> = Vec::new();
        for document in documents {
            structure_concepts.extend(render_structure_concepts(document, &context));
        }
        let linked_count = link_versions(&mut structure_concepts, &self.kinds.versioned_doc_types(), host);
        timings.insert("structure".into(), json!(round_tenth(stage_time.elapsed().as_secs_f64())));

        //==============================================================
        // ⑦ 요약 개념 (LLM + 인용 검사)
        //==============================================================
        stage_time = Instant::now();
        let run_summary = call.only.as_deref() != Some("structure") && self.options.summary.enabled;
        let mut summary = SummaryOutput::default();
        if run_summary {
            let settings = self.summary_settings()?;
            let cache_dir = self.cache_root(out_dir).join("llm");
            summary = generate_summary_concepts(documents, &structure_concepts, &settings, backend, &cache_dir, call.force_llm, progress)?;
            let has_errors = summary.report.get("errors").and_then(|value| value.as_array()).map(|list| !list.is_empty()).unwrap_or(false);
            if has_errors && self.options.llm.required {
                return Err(format!("요약 개념 LLM 오류: {}", summary.report["errors"]));
            }
        }
        timings.insert("summary".into(), json!(round_tenth(stage_time.elapsed().as_secs_f64())));

        //==============================================================
        // ⑧ 파일 쓰기 · 사라진 것 지우기 · 잠금 파일
        //==============================================================
        stage_time = Instant::now();
        let generator_actor = host.generator_actor();
        let mut writer = ConceptWriter::new(out_dir, &now, &self.profile, call.dry_run);
        for draft in &structure_concepts {
            writer.write(draft, &generator_actor, Some(&host.validator_actor()))?; // 규칙 개념 = 검사기가 확인
        }
        let llm_label = if self.options.llm.label.is_empty() { self.options.llm.model.clone() } else { self.options.llm.label.clone() };
        let llm_actor = format!("{}+{}", generator_actor, llm_label);
        for draft in &summary.concepts {
            writer.write(draft, &llm_actor, Some(&host.quote_actor()))?; // 요약 개념 = 인용 검사 통과
        }
        // 지우기 대상은 이번에 만든 type 만 (원본을 골라 부분 실행할 때는 지우지 않음)
        let mut produced_types: Vec<String> = self.kinds.structure_types();
        if run_summary {
            produced_types.extend(self.kinds.summary_type_names());
        }
        if !call.files.is_empty() {
            produced_types.clear();
        }
        writer.remove_stale(&produced_types, &host.generator_prefix())?;
        if let (Some(lock), false) = (&collected.lock, call.dry_run) {
            lock.save(out_dir)?;
        }

        //==============================================================
        // ⑧ index.md · log.md
        //==============================================================
        let mut index_count = 0usize;
        if !call.dry_run {
            index_count = write_indexes(out_dir, &self.options.bundle, &self.kinds, &self.profile, host)?;
            let only_text = call.only.clone().unwrap_or_else(|| "전부".to_string());
            let log_lines = make_log_lines(&writer, &collected, &generator_actor, &only_text);
            append_log(out_dir, &now[..10], &log_lines, &self.profile)?;
        }
        timings.insert("write".into(), json!(round_tenth(stage_time.elapsed().as_secs_f64())));

        //==============================================================
        // ⑨ 검사
        //==============================================================
        stage_time = Instant::now();
        let mut conformant = true;
        let validation = if call.dry_run {
            Value::Null
        } else {
            let report = validate_bundle(out_dir, &self.profile)?;
            conformant = report.is_conformant();
            report.to_json(50)
        };
        timings.insert("validate".into(), json!(round_tenth(stage_time.elapsed().as_secs_f64())));

        //==============================================================
        // ⑩ git — 로컬 커밋만 (기본 끔)
        //==============================================================
        let changed_count = writer.added.len() + writer.updated.len() + writer.removed.len();
        let git_result = if self.options.git.commit && !call.dry_run {
            let message = format!(
                "okf-builder {} build: 문서 {} · 쓴 파일 {} · 지운 파일 {} · id 변경 {}",
                env!("CARGO_PKG_VERSION"),
                documents.len(),
                writer.added.len() + writer.updated.len(),
                writer.removed.len(),
                collected.id_changes.len()
            );
            commit_bundle(out_dir, &self.options.git, &message)
        } else {
            json!({"enabled": false, "commit": null, "warning": ""})
        };

        //==============================================================
        // 결과
        //==============================================================
        let documents_json: Vec<Value> = documents.iter().map(document_json).collect();
        timings.insert("total".into(), json!(round_tenth(start_time.elapsed().as_secs_f64())));
        Ok(json!({
            "ok": true,
            "bundle": out_dir.display().to_string(),
            "okf_version": self.profile.okf_version,
            "counts": {
                "files": collected.sources.len(), "documents": documents.len(), "skipped": collected.skipped.len(),
                "failed": collected.failed.len(), "structure_concepts": structure_concepts.len(),
                "summary_concepts": summary.concepts.len(), "deprecated_versions": linked_count,
                "added": writer.added.len(), "updated": writer.updated.len(), "unchanged": writer.unchanged.len(),
                "removed": writer.removed.len(), "changed": changed_count, "index_written": index_count,
                "plan_llm_calls": collected.plan_calls,
            },
            "documents": documents_json,
            "summary": Value::Object(summary.report),
            "removed": writer.removed,
            "failed": pairs_json(&collected.failed, "error"),
            "skipped": pairs_json(&collected.skipped, "same_as"),
            "id_changes": pairs_json(&collected.id_changes, "to"),
            "validate": validation,
            "conformant": conformant,
            "git": git_result,
            "now": now, "dry_run": call.dry_run,
            "elapsed_sec": Value::Object(timings),
        }))
    }
}

//------------------------------------------------------------------
// 원본 처리 결과 (collect_documents)
//------------------------------------------------------------------
#[derive(Debug, Default)]
pub struct Collected {
    pub documents: Vec<DocumentStructure>,   // 문서 구조들
    pub sources: Vec<SourceFile>,            // 원본 목록 (sha 채움)
    pub failed: Vec<(String, String)>,       // (원본, 파싱 오류)
    pub skipped: Vec<(String, String)>,      // (원본, 같은 판의 첫 원본)
    pub id_changes: Vec<(String, String)>,   // (옛 문서 경로, 새 문서 경로)
    pub plan_calls: usize,                   // 계획에 부른 LLM 수
    pub lock: Option<LockFile>,              // 새 잠금 (plan.mode=rule 이면 None)
}

//------------------------------------------------------------------
// 이번 실행 시각 (호출 옵션에 고정 값이 있으면 그것)
//------------------------------------------------------------------
fn call_now(call: &CallOptions) -> String {
    if call.now.is_empty() {
        return now_iso();
    }
    call.now.clone()
}

//------------------------------------------------------------------
// 소수 한 자리
//------------------------------------------------------------------
fn round_tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

//------------------------------------------------------------------
// (경로, 값) 짝 목록 → [{"source": …, "<이름>": …}]
//------------------------------------------------------------------
fn pairs_json(pairs: &[(String, String)], second: &str) -> Vec<Value> {
    let first = if second == "to" { "from" } else { "source" };
    pairs.iter().map(|(left, right)| json!({first: left, second: right})).collect()
}

//------------------------------------------------------------------
// 문서 하나의 결과 JSON
//------------------------------------------------------------------
fn document_json(document: &DocumentStructure) -> Value {
    let mut chapters: Vec<String> = Vec::new();
    for unit in &document.units {
        if !unit.chapter.is_empty() && !chapters.contains(&unit.chapter) {
            chapters.push(unit.chapter.clone());
        }
    }
    json!({
        "path": document.source.rel_path, "kind": document.kind, "title": document.name,
        "id": document.doc_rel_path().trim_end_matches(".md"), "effective_date": document.effective_date,
        "domain": document.domain, "plan_source": document.plan_source, "unit_marker": document.unit_marker,
        "units": document.units.len(), "chapters": chapters.len(), "warnings": document.warnings,
    })
}

//------------------------------------------------------------------
// log.md 에 쓸 줄 만들기 (바뀐 것이 없으면 빈 목록 → 기록하지 않음)
//------------------------------------------------------------------
fn make_log_lines(writer: &ConceptWriter, collected: &Collected, generator_actor: &str, only_text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let has_change = writer.added.len() + writer.updated.len() + writer.removed.len() > 0;
    if !has_change && collected.failed.is_empty() && collected.id_changes.is_empty() {
        return lines;
    }
    lines.push(format!(
        "**생성**: `{}` 가 원본 {}개로 다시 만듦 (실행 범위: {}). 추가 {} · 변경 {} · 삭제 {}.",
        generator_actor,
        collected.sources.len(),
        only_text,
        writer.added.len(),
        writer.updated.len(),
        writer.removed.len()
    ));
    for rel_path in writer.removed.iter().take(MAX_LOG_REMOVED) {
        lines.push(format!("**삭제**: `{}` (원본에서 사라짐)", rel_path));
    }
    for (rel_path, error) in &collected.failed {
        lines.push(format!("**실패**: `{}` 파싱 실패 — {}", rel_path, take_chars(error, MAX_LOG_ERROR_CHARS)));
    }
    for (rel_path, first_source) in &collected.skipped {
        lines.push(format!("**건너뜀**: `{}` — 같은 판 `{}` 이 이미 있음", rel_path, first_source));
    }
    for (old_path, new_path) in &collected.id_changes {
        lines.push(format!("**id 변경**: `{}` → `{}` (구조 계획을 다시 정함)", old_path, new_path));
    }
    lines
}
