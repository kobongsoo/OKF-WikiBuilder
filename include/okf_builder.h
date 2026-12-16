/*----------------------------------------------------------------------
 * okf_builder C ABI (ABI 1) — 원본 문서 폴더 → OKF 위키 번들
 * - 문자열은 모두 UTF-8 · NUL 끝
 * - DLL 이 돌려준 char* 는 okfb_free 로 돌려줌 (okfb_version · okfb_last_error 는 빼고)
 * - 반환값 = 상태 코드 (OKFB_OK = 0), 결과는 out 포인터 (JSON)
 * - 핸들 하나는 한 번에 작업 하나 · 같은 번들 폴더 동시 빌드는 OKFB_EBUSY
 *----------------------------------------------------------------------*/
#ifndef OKF_BUILDER_H
#define OKF_BUILDER_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* 상태 코드 */
#define OKFB_OK            0
#define OKFB_EINVAL       -1   /* 널 포인터 · 잘못된 JSON · 모르는 옵션 */
#define OKFB_EIO          -2   /* 폴더를 읽거나 쓸 수 없음 */
#define OKFB_ERUNTIME     -3   /* struct_docparse 적재 실패 · 판이 낮음 */
#define OKFB_ELLM         -4   /* LLM 서버에 닿지 않음 (llm.required=true 일 때만 실패로 끝남) */
#define OKFB_EINVALID     -5   /* 번들이 OKF 적합성 검사를 통과하지 못함 (파일은 씀, out_json 채움) */
#define OKFB_EBUSY        -6   /* 같은 번들을 다른 빌드가 쓰는 중 */
#define OKFB_ECANCELLED   -7   /* 진행 콜백이 멈추라고 함 */
#define OKFB_EPANIC      -99

typedef struct OkfbHandle OkfbHandle;

/* level 0=정보 1=경고 2=오류 */
typedef void    (*okfb_log_fn)(int32_t level, const char* msg, void* user);
/* stage = "parse" | "plan" | "summary" … — 0 이 아닌 값을 돌려주면 멈춤 */
typedef int32_t (*okfb_progress_fn)(const char* stage, int32_t done, int32_t total, const char* item, void* user);
/* 호스트가 LLM 을 대신 부를 때: 요청 = OpenAI chat 요청 JSON, 응답 = OpenAI chat 응답 JSON
 * (*out 은 호스트가 malloc, DLL 은 okfb_llm_free_fn 으로 돌려줌) — 0 = 성공 */
typedef int32_t (*okfb_llm_fn)(const char* request_json, char** out_response_json, void* user);
typedef void    (*okfb_llm_free_fn)(char* p, void* user);

uint32_t    okfb_abi_version(void);          /* 1 */
const char* okfb_version(void);              /* "0.1.0 okf=0.3 sdp>=0.7.0 prompts=plan-p2" — 해제하지 않음 */

int32_t okfb_open(const char* options_json, okfb_log_fn log, void* user, OkfbHandle** out);
void    okfb_close(OkfbHandle* h);
int32_t okfb_set_llm(OkfbHandle* h, okfb_llm_fn call, okfb_llm_free_fn release, void* user);  /* call 이 널이면 HTTP 로 되돌림 */

int32_t okfb_formats(OkfbHandle* h, char** out_json);

/* src_dir = 폴더 하나, 또는 JSON 배열 글 '["/a","/b"]' */
/* 계획만 — 파싱 · 요약표 · 구조 계획까지 하고 번들은 쓰지 않음 */
int32_t okfb_plan(OkfbHandle* h, const char* src_dir, const char* bundle_dir, const char* call_opts_json,
                  okfb_progress_fn progress, void* user, char** out_json);
/* 만들기 — bundle_dir 이 없으면 만들고, 있으면 증분 */
int32_t okfb_build(OkfbHandle* h, const char* src_dir, const char* bundle_dir, const char* call_opts_json,
                   okfb_progress_fn progress, void* user, char** out_json);
/* 검사 — 번들 index.md 의 okf_version 판으로 */
int32_t okfb_validate(OkfbHandle* h, const char* bundle_dir, char** out_json);
/* 검사 확장 (0.1.2) — options_json = {"all_warnings":bool, "errorbook":"경로", "rules":{"status_trust_mismatch":bool}} (널이면 기본) */
int32_t okfb_validate_ex(OkfbHandle* h, const char* bundle_dir, const char* options_json, char** out_json);
/* 판 옮기기 — 원본 파싱 · LLM 없이 */
int32_t okfb_migrate(OkfbHandle* h, const char* bundle_dir, const char* to_okf_version, const char* call_opts_json, char** out_json);
/* 번들 읽기 — 개념들(앞머리 · 본문 · 풀린 본문 링크 · 신뢰 등급)을 JSON 으로 (LLM · sdp 없이) */
int32_t okfb_read_bundle(OkfbHandle* h, const char* bundle_dir, char** out_json);
/* 문서 하나의 요약표 (LLM 에 들어가는 것) */
int32_t okfb_profile(OkfbHandle* h, const char* file_path, char** out_json);

const char* okfb_last_error(void);           /* 이 스레드의 마지막 오류문 — 해제하지 않음 */
void        okfb_free(char* p);

#ifdef __cplusplus
}
#endif

#endif /* OKF_BUILDER_H */
