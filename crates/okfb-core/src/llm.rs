//----------------------------------------------------------------------
// LLM 연결 (설계서 3.5) — OpenAI 호환 /v1/chat/completions 를 HTTP 로 부르거나, 호스트 콜백으로 넘긴다
// - 온도 0 · thinking 끔(chat_template_kwargs.enable_thinking=false) 이 기본 → JSON 만 받으려고
// - 서버가 response_format(json_schema)을 거절(4xx · 5xx)하면 끄고 프롬프트 JSON 으로 다시 부른다
// - API 키는 옵션에 넣지 않는다 → llm.api_key_env 에 든 환경변수 이름으로 읽음
//----------------------------------------------------------------------

//--------------------------------------------------------------------------------
// 호출 예시
// let mut client = HttpLlm::new(&options.llm);
// let content = client.chat(&json!([{"role": "user", "content": "…"}]), Some(&schema))?;
//--------------------------------------------------------------------------------

use serde_json::{json, Value};
use std::time::Duration;

use crate::options::LlmOptions;

//----------------------------------------------------------------------
// 전역 상수
//----------------------------------------------------------------------
const RETRY_WAIT_SECONDS: u64 = 3; // 실패 뒤 다시 부르기 전 대기
const MAX_ERROR_CHARS: usize = 300; // 오류 글 길이 상한

//------------------------------------------------------------------
// LLM 하나 (HTTP · 콜백 공통)
//------------------------------------------------------------------
pub trait LlmBackend {
    //------------------------------------------------------------------
    // 채팅 한 번
    // -in : messages = [{"role": "system", "content": "…"}, …]
    // -in : schema = 응답 JSON 스키마 (서버가 받으면 쓰고, 못 받으면 무시)
    // -out: Ok(답 글) | Err(오류)
    //------------------------------------------------------------------
    fn chat(&mut self, messages: &Value, schema: Option<&Value>) -> Result<String, String>;

    //------------------------------------------------------------------
    // 캐시 키에 넣는 모델 이름 (같은 모델이면 같은 키)
    //------------------------------------------------------------------
    fn model_name(&self) -> String;
}

//------------------------------------------------------------------
// [bong][2026-12-10] OpenAI chat 요청 본문 (HTTP · 호스트 콜백 공통)
// => 전에는 호스트 콜백 요청에 model · messages 만 넣어서, qwen 같은 생각 모델이 생각 모드로 답해
//    content 가 비었음 (요약 개념 0개). 이제 두 길 모두 같은 본문을 씀
// -in : options = llm 옵션 (model · temperature · max_tokens · enable_thinking)
// -in : schema = 응답 JSON 스키마 (None 이면 response_format 을 넣지 않음)
//------------------------------------------------------------------
pub fn chat_request_body(options: &LlmOptions, messages: &Value, schema: Option<&Value>) -> Value {
    let mut body = json!({
        "model": options.model,
        "messages": messages,
        "temperature": options.temperature,          // 0~2 : 0 = 같은 입력이면 같은 답
        "max_tokens": options.max_tokens,
        "chat_template_kwargs": {"enable_thinking": options.enable_thinking},
    });
    if let Some(schema) = schema {
        body["response_format"] = json!({"type": "json_schema", "json_schema": {"name": "okf_output", "schema": schema}});
    }
    body
}

//######################################################################################################
// OpenAI 호환 HTTP
//######################################################################################################
pub struct HttpLlm {
    options: LlmOptions,    // url · model · 온도 · 토큰 · 시간 · 재시도
    use_json_schema: bool,  // 서버가 거절하면 false 로 바뀜
    agent: ureq::Agent,     // HTTP 클라이언트 (연결 재사용)
}

impl HttpLlm {
    pub fn new(options: &LlmOptions) -> HttpLlm {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(options.timeout_sec)).build();
        HttpLlm { options: options.clone(), use_json_schema: options.json_schema, agent }
    }

    //------------------------------------------------------------------
    // 요청 본문 만들기
    //------------------------------------------------------------------
    fn request_body(&self, messages: &Value, schema: Option<&Value>) -> Value {
        chat_request_body(&self.options, messages, if self.use_json_schema { schema } else { None })
    }

    //------------------------------------------------------------------
    // API 키 (환경변수 이름이 있을 때만)
    //------------------------------------------------------------------
    fn api_key(&self) -> Option<String> {
        if self.options.api_key_env.is_empty() {
            return None;
        }
        std::env::var(&self.options.api_key_env).ok()
    }
}

impl LlmBackend for HttpLlm {
    fn chat(&mut self, messages: &Value, schema: Option<&Value>) -> Result<String, String> {
        let mut last_error = String::new();
        let mut attempt: u32 = 0;
        while attempt <= self.options.retry {
            let body = self.request_body(messages, schema);
            let mut request = self.agent.post(&self.options.url).set("Content-Type", "application/json");
            if let Some(key) = self.api_key() {
                request = request.set("Authorization", &format!("Bearer {}", key));
            }
            match request.send_json(body) {
                //-------------------------------------------------------------------
                Ok(response) => {
                    let data: Value = match response.into_json() {
                        Ok(data) => data,
                        Err(error) => {
                            last_error = format!("응답 JSON 오류: {}", error);
                            attempt += 1;
                            continue;
                        }
                    };
                    let content = data["choices"][0]["message"]["content"].as_str().unwrap_or("").to_string();
                    return Ok(content);
                }
                //-------------------------------------------------------------------
                Err(ureq::Error::Status(code, response)) => {
                    if self.use_json_schema && schema.is_some() {
                        // response_format 을 못 받는 서버 → 끄고 바로 다시 (시도 횟수는 쓰지 않음)
                        self.use_json_schema = false;
                        continue;
                    }
                    let text = response.into_string().unwrap_or_default();
                    last_error = format!("HTTP {}: {}", code, text.chars().take(MAX_ERROR_CHARS).collect::<String>());
                }
                //-------------------------------------------------------------------
                Err(error) => {
                    last_error = format!("{}", error).chars().take(MAX_ERROR_CHARS).collect();
                }
            }
            attempt += 1;
            if attempt <= self.options.retry {
                std::thread::sleep(Duration::from_secs(RETRY_WAIT_SECONDS));
            }
        }
        Err(last_error)
    }

    fn model_name(&self) -> String {
        self.options.model.clone()
    }
}

//######################################################################################################
// 호스트 콜백 (okfb_set_llm) — 요청 JSON 을 넘기고 답 글을 받는다
//######################################################################################################
pub struct CallbackLlm {
    pub model: String,                                            // 캐시 키용 모델 이름
    pub options: LlmOptions,                                      // [bong][2026-12-10] 요청 본문용 (온도 · 토큰 · 생각 끔 · 스키마)
    pub call: Box<dyn FnMut(&Value) -> Result<String, String> + Send>, // 요청 → 답 글
}

impl LlmBackend for CallbackLlm {
    fn chat(&mut self, messages: &Value, schema: Option<&Value>) -> Result<String, String> {
        // [bong][2026-12-10] HTTP 와 같은 본문 (호스트는 그대로 보내면 됨)
        let mut options = self.options.clone();
        options.model = self.model.clone();
        let schema_to_send = if self.options.json_schema { schema } else { None };
        let request = chat_request_body(&options, messages, schema_to_send);
        (self.call)(&request)
    }

    fn model_name(&self) -> String {
        self.model.clone()
    }
}

#[cfg(test)]
mod callback_tests {
    use super::*;

    // [bong][2026-12-10] 호스트 콜백 요청도 HTTP 와 같은 본문 (생각 끔 · 토큰 · 온도 · 스키마)
    #[test]
    fn callback_request_matches_http_body() {
        let options: LlmOptions = serde_json::from_value(json!({"model": "m", "max_tokens": 1234})).unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Value::Null));
        let seen_inner = seen.clone();
        let mut backend = CallbackLlm {
            model: "m".to_string(),
            options: options.clone(),
            call: Box::new(move |request: &Value| {
                *seen_inner.lock().unwrap() = request.clone();
                Ok("{}".to_string())
            }),
        };
        let messages = json!([{"role": "user", "content": "안녕"}]);
        let schema = json!({"type": "object"});
        backend.chat(&messages, Some(&schema)).unwrap();
        let request = seen.lock().unwrap().clone();
        assert_eq!(request, chat_request_body(&options, &messages, if options.json_schema { Some(&schema) } else { None }));
        assert_eq!(request["max_tokens"], 1234);
        assert_eq!(request["chat_template_kwargs"]["enable_thinking"], false);
    }
}
