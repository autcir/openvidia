//! Protocol layer (wave 4): one SSE relay for all three surfaces, the pure part of
//! compaction, and the Anthropic Messages request translation (with vision).

#![forbid(unsafe_code)]

pub mod anthropic;
pub mod cloudcode;
pub mod cloudcode_request;
pub mod cloudcode_response;
pub mod compaction;
pub mod messages;
pub mod responses;
pub mod sanitize;
pub mod sse;
