//----------------------------------------------------------------------
// okf_builder 러스트 예제 — 문서 폴더 → OKF 위키 번들
// - 실행 : cargo run -- <okf_builder 라이브러리> <문서폴더> <위키폴더> [옵션.json]
//   예   : cargo run -- ../../lib/libokf_builder.dylib ~/문서/회사규정 ~/위키/회사
// - 옵션을 안 주면 LLM 없이 규칙으로 (plan.mode=rule, 요약 끔)
// - sdp 위치는 환경변수 OKFB_SDP_LIB 또는 옵션 "sdp": {"lib": "…"}
// - 바인딩 : bindings/rust/okf_builder.rs (이 파일 하나를 복사해 쓰면 됨)
//----------------------------------------------------------------------
#[path = "../../../bindings/rust/okf_builder.rs"]
mod okf_builder;

use okf_builder::{OkfBuilder, OKFB_EINVALID};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("사용법: {} <okf_builder 라이브러리> <문서폴더> <위키폴더> [옵션.json]", args[0]);
        std::process::exit(1);
    }
    let lib_path = &args[1];
    let src_dir = &args[2];
    let bundle_dir = &args[3];

    // 1) 옵션 — 파일을 주면 그것, 아니면 LLM 없이
    let options_json = match args.get(4) {
        Some(path) => std::fs::read_to_string(path).expect("옵션 파일을 읽을 수 없음"),
        None => r#"{"plan": {"mode": "rule"}, "summary": {"enabled": false}}"#.to_string(),
    };

    // 2) 열기
    let builder = match OkfBuilder::open(lib_path, &options_json) {
        Ok(builder) => builder,
        Err(error) => {
            eprintln!("[error] 열기 실패: {}", error);
            std::process::exit(1);
        }
    };
    println!("* okf_builder {}", builder.version());

    // 3) 만들기 (진행 콜백 : true = 계속)
    let result = builder.build(src_dir, bundle_dir, "{}", |stage, done, total, item| {
        eprintln!("  {:8} {}/{}  {}", stage, done + 1, total, item);
        true
    });
    match result {
        Ok(report) => {
            println!("* 문서 {} · 개념 {} · 적합 {}", report["counts"]["documents"], report["counts"]["added"], report["conformant"]);
        }
        Err(error) if error.code == OKFB_EINVALID => {
            // 번들은 썼지만 형식 검사 실패 → 결과 JSON 은 error.result
            eprintln!("[주의] 형식 검사 실패: {}", error);
        }
        Err(error) => {
            eprintln!("[error] 만들기 실패: {}", error);
            std::process::exit(1);
        }
    }

    // 4) 검사만 따로
    match builder.validate(bundle_dir) {
        Ok(report) => println!("* 검사: 적합 {} · 오류 {} · 경고 {}", report["conformant"], report["error_count"], report["warning_count"]),
        Err(error) => eprintln!("[error] 검사 실패: {}", error),
    }
}
