//----------------------------------------------------------------------
#![recursion_limit = "256"]
// okfb-core — OKF 빌더 본체 (설계서 OKF/plan/OKF빌더_DLL_설계서_20261210.md)
//----------------------------------------------------------------------
pub mod text;
pub mod yaml;
pub mod pyjson;
pub mod format;
pub mod model;
pub mod sources;
pub mod sdp;
pub mod kinds;
pub mod options;
pub mod structure;
pub mod rule;
pub mod writer;
pub mod finalize;
pub mod build;
pub mod validate;
pub mod errorbook; // [bong][2026-12-16] 오류장부 (AR-002)
pub mod quote_check;
pub mod llm;
pub mod concepts;
pub mod markers;
pub mod profile;
pub mod domains;
pub mod lock;
pub mod plan;
pub mod git;
pub mod migrate;
