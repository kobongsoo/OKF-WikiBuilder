/*----------------------------------------------------------------------
 * okf_builder C 예제 — 문서 폴더 → OKF 위키 번들
 * - 빌드 (macOS) : cc example.c -I../../include -L../../lib -lokf_builder -Wl,-rpath,@loader_path/../../lib -o example
 * - 빌드 (리눅스) : gcc example.c -I../../include -L../../lib -lokf_builder -Wl,-rpath,'$ORIGIN/../../lib' -o example
 * - 빌드 (Windows MSVC) : build_win.cmd
 * - 실행 : ./example <문서폴더> <위키폴더> [옵션.json]
 *          옵션을 안 주면 LLM 없이 규칙으로 (plan.mode=rule, 요약 끔)
 *          sdp 위치는 환경변수 OKFB_SDP_LIB 또는 옵션 "sdp": {"lib": "…"}
 * - 출처 : include/okf_builder.h (ABI 1), doc/연동설명서.md
 *----------------------------------------------------------------------*/
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "okf_builder.h"

/*------------------------------------------------------------------
 * 파일 전체 읽기 (옵션 JSON 파일용)
 * -in : path = 'options.json'
 * -out: 읽은 글 (malloc, 호출한 쪽이 free) — 실패면 NULL
 *------------------------------------------------------------------*/
static char* read_file(const char* path) {
    FILE* file = fopen(path, "rb");
    if (file == NULL) {
        return NULL;
    }
    fseek(file, 0, SEEK_END);
    long size = ftell(file);
    fseek(file, 0, SEEK_SET);
    char* text = (char*)malloc((size_t)size + 1);
    size_t read_size = fread(text, 1, (size_t)size, file);
    text[read_size] = 0;
    fclose(file);
    return text;
}

/*------------------------------------------------------------------
 * 로그 콜백 — level 0=정보 1=경고 2=오류
 *------------------------------------------------------------------*/
static void on_log(int32_t level, const char* message, void* user) {
    (void)user;
    if (level >= 1) {
        fprintf(stderr, "[log %d] %s\n", level, message);
    }
}

/*------------------------------------------------------------------
 * 진행 콜백 — stage = "parse" | "plan" | "summary"
 * -out: 0 = 계속, 0 이 아니면 멈춤 (OKFB_ECANCELLED)
 *------------------------------------------------------------------*/
static int32_t on_progress(const char* stage, int32_t done, int32_t total, const char* item, void* user) {
    (void)user;
    fprintf(stderr, "  %-8s %d/%d  %s\n", stage, done + 1, total, item);
    return 0;
}

/*------------------------------------------------------------------
 * 상태 코드 확인 → 실패면 마지막 오류문 출력
 * -out: 1 = 성공, 0 = 실패
 *------------------------------------------------------------------*/
static int check(int32_t code, const char* what) {
    if (code == OKFB_OK) {
        return 1;
    }
    fprintf(stderr, "[error] %s 실패 (코드 %d): %s\n", what, code, okfb_last_error());
    return 0;
}

int main(int argc, char** argv) {
    if (argc < 3) {
        fprintf(stderr, "사용법: %s <문서폴더> <위키폴더> [옵션.json]\n", argv[0]);
        return 1;
    }
    const char* src_dir = argv[1];
    const char* bundle_dir = argv[2];

    /* 1) ABI 판 확인 — 헤더와 DLL 이 맞는지 */
    if (okfb_abi_version() != 1) {
        fprintf(stderr, "[error] ABI 판이 다름: %u\n", okfb_abi_version());
        return 1;
    }
    printf("* okf_builder %s\n", okfb_version());   /* 해제하지 않음 */

    /* 2) 옵션 — 파일을 주면 그것, 아니면 LLM 없이 */
    char* options_text = NULL;
    if (argc >= 4) {
        options_text = read_file(argv[3]);
        if (options_text == NULL) {
            fprintf(stderr, "[error] 옵션 파일을 읽을 수 없음: %s\n", argv[3]);
            return 1;
        }
    } else {
        const char* rule_options = "{\"plan\": {\"mode\": \"rule\"}, \"summary\": {\"enabled\": false}}";
        options_text = (char*)malloc(strlen(rule_options) + 1);
        strcpy(options_text, rule_options);
    }

    /* 3) 핸들 열기 */
    OkfbHandle* handle = NULL;
    int ok = check(okfb_open(options_text, on_log, NULL, &handle), "okfb_open");
    free(options_text);
    if (!ok) {
        return 1;
    }

    /* 4) 만들기 — 결과 JSON 은 out_json (okfb_free 로 돌려줌) */
    char* out_json = NULL;
    int32_t code = okfb_build(handle, src_dir, bundle_dir, "{}", on_progress, NULL, &out_json);
    if (code == OKFB_OK || code == OKFB_EINVALID) {
        /* OKFB_EINVALID = 번들은 썼지만 형식 검사를 통과하지 못함 → 결과 JSON 은 있음 */
        printf("%s\n", out_json);
        okfb_free(out_json);
    } else {
        check(code, "okfb_build");
    }

    /* 5) 검사만 따로 */
    char* validate_json = NULL;
    if (check(okfb_validate(handle, bundle_dir, &validate_json), "okfb_validate")) {
        printf("* 검사: %.200s\n", validate_json);
        okfb_free(validate_json);
    }

    /* 6) 닫기 */
    okfb_close(handle);
    return (code == OKFB_OK) ? 0 : 1;
}
