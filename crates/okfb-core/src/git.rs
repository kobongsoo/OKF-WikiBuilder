//----------------------------------------------------------------------
// ⑩ git — 로컬 커밋만, 기본 끔 (설계서 4.12)
// - 시스템의 git 명령을 부른다 (라이브러리를 묶지 않음). 없으면 경고만 남기고 빌드는 성공
// - 하지 않는 것 : push · pull · fetch · remote · 브랜치 · 태그 → URL · 계정 · 토큰을 받지 않는다
// - 작성자는 git.author (기본 'okf-builder <okf-builder@localhost>') — 사람 계정을 쓰지 않음
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let result = commit_bundle(&bundle_dir, &options.git, "okf-builder 0.1.0 build: …");
// // {"enabled": true, "commit": "a1b2c3d", "warning": ""}
//--------------------------------------------------------------------------------

use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;

use crate::model::write_text;
use crate::options::GitOptions;

//------------------------------------------------------------------
// git 명령 하나 실행
// -out: Ok(표준 출력) | Err(오류 글)
//------------------------------------------------------------------
fn run_git(bundle_dir: &Path, args: &[&str], author: Option<(&str, &str)>) -> Result<String, String> {
    let mut command = Command::new("git");
    command.current_dir(bundle_dir).args(args);
    // 사용자 · 전역 설정의 서명 · 훅이 끼어들지 않게 이 커밋에만 값을 줌
    command.env("GIT_TERMINAL_PROMPT", "0");
    if let Some((name, email)) = author {
        command.env("GIT_AUTHOR_NAME", name).env("GIT_AUTHOR_EMAIL", email);
        command.env("GIT_COMMITTER_NAME", name).env("GIT_COMMITTER_EMAIL", email);
    }
    let output = command.output().map_err(|error| format!("git 을 실행할 수 없음: {}", error))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("git {} 실패: {}", args.join(" "), stderr));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

//------------------------------------------------------------------
// 'okf-builder <okf-builder@localhost>' → ('okf-builder', 'okf-builder@localhost')
//------------------------------------------------------------------
fn split_author(author: &str) -> (String, String) {
    match (author.find('<'), author.rfind('>')) {
        (Some(start), Some(end)) if end > start => (author[..start].trim().to_string(), author[start + 1..end].trim().to_string()),
        _ => (author.trim().to_string(), "okf-builder@localhost".to_string()),
    }
}

//------------------------------------------------------------------
// 번들 커밋 — 바뀐 것이 없으면 커밋하지 않음
// -in : bundle_dir = 번들 폴더, options = git 옵션, message = 커밋 메시지
// -out: Value = {"enabled": true, "commit": "해시" | null, "warning": ""}
//------------------------------------------------------------------
pub fn commit_bundle(bundle_dir: &Path, options: &GitOptions, message: &str) -> Value {
    let warn = |text: String| json!({"enabled": true, "commit": null, "warning": text});

    // 1) 저장소 확인 (없으면 init 옵션일 때만 만듦)
    let has_repo = bundle_dir.join(".git").exists();
    if !has_repo {
        if !options.init {
            return warn("번들 폴더가 git 저장소가 아니라 커밋하지 않음 (git.init=true 면 만듦)".to_string());
        }
        if let Err(error) = run_git(bundle_dir, &["init", "-q"], None) {
            return warn(error);
        }
        // 캐시는 크고 다시 만들 수 있어 커밋에서 뺌 (잠금 파일은 넣음)
        let ignore_path = bundle_dir.join(".gitignore");
        let existing = std::fs::read_to_string(&ignore_path).unwrap_or_default();
        if !existing.lines().any(|line| line.trim() == ".okf-cache/") {
            let _ = write_text(&ignore_path, &format!("{}{}.okf-cache/\n", existing, if existing.is_empty() || existing.ends_with('\n') { "" } else { "\n" }));
        }
    }

    // 2) 바뀐 것이 있는지
    if let Err(error) = run_git(bundle_dir, &["add", "-A"], None) {
        return warn(error);
    }
    let status = match run_git(bundle_dir, &["status", "--porcelain"], None) {
        Ok(status) => status,
        Err(error) => return warn(error),
    };
    if status.trim().is_empty() {
        return json!({"enabled": true, "commit": null, "warning": "바뀐 것 없음"});
    }

    // 3) 커밋 (서명 · 훅 끔)
    let (name, email) = split_author(&options.author);
    let commit_args = ["-c", "commit.gpgsign=false", "commit", "-q", "--no-verify", "-m", message];
    if let Err(error) = run_git(bundle_dir, &commit_args, Some((&name, &email))) {
        return warn(error);
    }
    match run_git(bundle_dir, &["rev-parse", "--short", "HEAD"], None) {
        Ok(hash) => json!({"enabled": true, "commit": hash.trim(), "warning": ""}),
        Err(error) => warn(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn author() {
        assert_eq!(split_author("okf-builder <okf-builder@localhost>"), ("okf-builder".into(), "okf-builder@localhost".into()));
    }
}
