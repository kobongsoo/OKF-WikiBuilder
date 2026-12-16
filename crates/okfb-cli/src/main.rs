//----------------------------------------------------------------------
// okfb — OKF 빌더 명령줄 (설계서 3.6)
// - 실행 : okfb build <원본폴더>... --out <번들폴더> [--options opts.json] [--call call.json]
//         okfb plan <원본폴더>... --out <번들폴더> [--options …]   (계획만 · 잠금 파일)
//         okfb validate <번들> [--json] [--all] [--errorbook <파일>] [--status-trust] · okfb migrate <번들> --to 0.4 · okfb profile <파싱결과.json> · okfb formats
//          okfb validate <번들폴더> [--options opts.json]
//          okfb version
// - DLL 과 같은 okfb-core 를 쓰므로 결과가 같다
//----------------------------------------------------------------------

use std::path::PathBuf;
use std::process::ExitCode;

use okfb_core::build::Builder;
use okfb_core::options::{CallOptions, Options};

// [bong][2026-12-16] 값을 받지 않는 스위치 — 뒤에 오는 번들 경로를 값으로 먹지 않게 (AR-002)
// => 예: 'okfb validate --all <번들>' 에서 <번들> 이 --all 의 값이 되던 문제
const SWITCH_FLAGS: [&str; 3] = ["json", "all", "status-trust"];

//------------------------------------------------------------------
// 명령줄 인자 나누기
// -out: (positional, flags) — flags 는 '--이름 값' 짝
//------------------------------------------------------------------
fn split_args(args: &[String]) -> (Vec<String>, Vec<(String, String)>) {
    let mut positional: Vec<String> = Vec::new();
    let mut flags: Vec<(String, String)> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if let Some(name) = arg.strip_prefix("--") {
            let is_switch = SWITCH_FLAGS.contains(&name); // [bong][2026-12-16] 스위치는 값 없음
            let has_value = !is_switch && index + 1 < args.len() && !args[index + 1].starts_with("--");
            if has_value {
                flags.push((name.to_string(), args[index + 1].clone()));
                index += 2;
            } else {
                flags.push((name.to_string(), String::new())); // 값 없는 스위치
                index += 1;
            }
            continue;
        }
        positional.push(arg.clone());
        index += 1;
    }
    (positional, flags)
}

//------------------------------------------------------------------
// 플래그 값 (없으면 None)
//------------------------------------------------------------------
fn flag<'a>(flags: &'a [(String, String)], name: &str) -> Option<&'a str> {
    flags.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
}

//------------------------------------------------------------------
// JSON 옵션 읽기 (파일 경로 또는 '{…}' 글)
//------------------------------------------------------------------
fn read_json_arg(value: Option<&str>) -> Result<String, String> {
    match value {
        None => Ok(String::new()),
        Some(text) if text.trim_start().starts_with('{') => Ok(text.to_string()),
        Some(path) => std::fs::read_to_string(path).map_err(|error| format!("{}: {}", path, error)),
    }
}

//------------------------------------------------------------------
// build 명령
//------------------------------------------------------------------
fn run_build(positional: &[String], flags: &[(String, String)]) -> Result<i32, String> {
    if positional.is_empty() {
        return Err("원본 폴더를 하나 이상 주세요".to_string());
    }
    let out_dir = match flag(flags, "out") {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => return Err("--out <번들폴더> 가 필요합니다".to_string()),
    };
    let options = Options::from_json(&read_json_arg(flag(flags, "options"))?)?;
    let call = CallOptions::from_json(&read_json_arg(flag(flags, "call"))?)?;
    let builder = Builder::open(&options)?;
    let src_dirs: Vec<PathBuf> = positional.iter().map(PathBuf::from).collect();

    // 진행 알림은 표준 오류로 한 줄씩
    let mut progress = |event: &serde_json::Value| -> bool {
        eprintln!("{}", event);
        true
    };
    let report = builder.build(&src_dirs, &out_dir, &call, None, &mut progress)?;
    println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
    // [bong][2026-12-10] 번들이 적합성 검사를 통과하지 못하면 종료 코드 3 (validate 와 같게, 파일은 씀)
    let is_conformant = report.get("conformant").and_then(|value| value.as_bool()).unwrap_or(true);
    if !is_conformant {
        return Ok(3);
    }
    Ok(0)
}

//------------------------------------------------------------------
// validate 명령 => 적합하면 0, 부적합이면 3
// [bong][2026-12-16] AR-002 옵션 (DLL okfb_validate_ex 와 같은 lint_bundle 을 씀)
// -option : --all = 경고를 200개에서 자르지 않음 (JSON)
// -option : --errorbook <파일> = 오류장부를 읽어 비교하고 새로 씀 (new · open · closed)
// -option : --status-trust = status_trust_mismatch 규칙 켜기 (기본 꺼짐)
//------------------------------------------------------------------
fn run_validate(positional: &[String], flags: &[(String, String)]) -> Result<i32, String> {
    if positional.is_empty() {
        return Err("번들 폴더를 주세요".to_string());
    }
    let options = Options::from_json(&read_json_arg(flag(flags, "options"))?)?;
    let builder = Builder::open(&options)?;
    // [bong][2026-12-10] 번들 index.md 의 okf_version 판으로 검사 (DLL 의 okfb_validate 와 같게)
    let bundle_path = std::path::Path::new(&positional[0]);
    let profile = okfb_core::migrate::profile_for_bundle(bundle_path, &[&builder.profile])?;
    // [bong][2026-12-16] 점검 옵션 → 검사 + 오류장부
    let mut lint_options = okfb_core::errorbook::LintOptions::default();
    lint_options.all_warnings = flag(flags, "all").is_some();
    lint_options.errorbook = flag(flags, "errorbook").unwrap_or("").to_string();
    lint_options.rules.status_trust_mismatch = flag(flags, "status-trust").is_some();
    let now = okfb_core::build::now_iso();
    let report = okfb_core::errorbook::lint_bundle(bundle_path, &profile, &lint_options, &now)?;
    if flag(flags, "json").is_some() {
        println!("{}", serde_json::to_string_pretty(&report.to_json(lint_options.max_warnings())).unwrap_or_default());
    } else {
        println!("{}", report.to_text(15));
    }
    if report.is_conformant() {
        return Ok(0);
    }
    Ok(3)
}

//------------------------------------------------------------------
// plan 명령 — 계획만 (번들은 쓰지 않음)
//------------------------------------------------------------------
fn run_plan(positional: &[String], flags: &[(String, String)]) -> Result<i32, String> {
    if positional.is_empty() {
        return Err("원본 폴더를 하나 이상 주세요".to_string());
    }
    let out_dir = match flag(flags, "out") {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => return Err("--out <번들폴더> 가 필요합니다 (캐시 · 잠금 파일 위치)".to_string()),
    };
    let options = Options::from_json(&read_json_arg(flag(flags, "options"))?)?;
    let call = CallOptions::from_json(&read_json_arg(flag(flags, "call"))?)?;
    let builder = Builder::open(&options)?;
    let src_dirs: Vec<PathBuf> = positional.iter().map(PathBuf::from).collect();
    let mut progress = |event: &serde_json::Value| -> bool {
        eprintln!("{}", event);
        true
    };
    let report = builder.plan(&src_dirs, &out_dir, &call, None, &mut progress)?;
    println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(0)
}

//------------------------------------------------------------------
// profile 명령 — 문서 하나의 요약표 (LLM 에 무엇이 들어가는지)
// => 파싱 캐시 JSON(.okf-cache/parse/<sha>.json)을 주면 sdp 없이 봄
//------------------------------------------------------------------
fn run_profile(positional: &[String], flags: &[(String, String)]) -> Result<i32, String> {
    if positional.is_empty() {
        return Err("파싱 결과 JSON 파일을 주세요".to_string());
    }
    let options = Options::from_json(&read_json_arg(flag(flags, "options"))?)?;
    let text = std::fs::read_to_string(&positional[0]).map_err(|error| format!("{}: {}", positional[0], error))?;
    let parse_result: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&text).map_err(|error| format!("JSON 오류: {}", error))?;
    let file_name = flag(flags, "name").unwrap_or("document").to_string();
    let card = okfb_core::profile::build_profile(&file_name, &parse_result, &options.profile);
    println!("{}", serde_json::to_string_pretty(&card).unwrap_or_default());
    Ok(0)
}

//------------------------------------------------------------------
// migrate 명령 — 번들을 다른 OKF 판으로 다시 씀 (원본 파싱 · LLM 없이)
// -in : <번들> --to 0.4 [--options 옵션] [--call 호출옵션]
//------------------------------------------------------------------
fn run_migrate(positional: &[String], flags: &[(String, String)]) -> Result<i32, String> {
    if positional.is_empty() {
        return Err("번들 폴더를 주세요".to_string());
    }
    let to_version = match flag(flags, "to") {
        Some(version) if !version.is_empty() => version.to_string(),
        _ => return Err("--to <판> 이 필요합니다 (예: --to 0.4)".to_string()),
    };
    let options = Options::from_json(&read_json_arg(flag(flags, "options"))?)?;
    let call = CallOptions::from_json(&read_json_arg(flag(flags, "call"))?)?;
    let builder = Builder::open(&options)?;
    let to_profile = if builder.profile.okf_version == to_version {
        builder.profile.clone()
    } else {
        okfb_core::format::FormatProfile::load(Some(&to_version), None)?
    };
    let now = if call.now.is_empty() { okfb_core::build::now_iso() } else { call.now.clone() };
    let report = okfb_core::migrate::migrate_bundle(std::path::Path::new(&positional[0]), &to_profile, &builder.profile, &now, call.dry_run)?;
    println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(0)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("사용법: okfb <build|plan|validate|migrate|profile|formats|version> …");
        return ExitCode::from(2);
    }
    let command = args[0].clone();
    let (positional, flags) = split_args(&args[1..]);

    let result: Result<i32, String> = match command.as_str() {
        "version" => {
            println!("okf-builder {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        "build" => run_build(&positional, &flags),
        "validate" => run_validate(&positional, &flags),
        "plan" => run_plan(&positional, &flags),
        "profile" => run_profile(&positional, &flags),
        "migrate" => run_migrate(&positional, &flags),
        "formats" => {
            // 쓸 수 있는 OKF 판 (--options 로 바깥 프로필을 주면 그것도)
            let builder = Options::from_json(&read_json_arg(flag(&flags, "options")).unwrap_or_else(|_| "{}".into()))
                .and_then(|options| Builder::open(&options));
            match builder {
                Ok(builder) => {
                    println!("{}", serde_json::to_string_pretty(&builder.formats()).unwrap_or_default());
                    Ok(0)
                }
                Err(error) => Err(error),
            }
        }
        _ => Err(format!("모르는 명령: {}", command)),
    };
    match result {
        Ok(code) => ExitCode::from(code as u8),
        Err(error) => {
            eprintln!("[error] {}", error);
            ExitCode::from(1)
        }
    }
}
