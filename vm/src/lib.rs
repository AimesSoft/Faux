#![forbid(unsafe_code)]
mod code;
mod machine;
mod runtime;
pub use code::{Code, compile, compile_text, verify, verify_text};
pub use machine::{Failure, Run, Session};
