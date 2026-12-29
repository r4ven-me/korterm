//! Writing the application's own files (host groups, saved passwords, quick commands).
//!
//! Backed by `kor_core::files`.

pub use kor_core::files::{write_private, write_private_bytes, write_private_if_missing};
