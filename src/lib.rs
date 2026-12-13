//! Persistent local memory for AI coding agents, packaged as a library and a
//! console binary.
//!
//! This crate is the Rust rebuild of the TypeScript `opencode-mem` plugin. The
//! binary (`opencode-mem`) is a thin shell around [`runtime::run`]: the main
//! thread parses arguments and reports errors, while a worker thread performs
//! all storage, embedding and network work. The modules are public so the
//! storage format, path rules and redaction helpers can be tested and reused
//! directly, and so the documentation examples below are executable doctests.
//!
//! # What is where
//!
//! | Module | Responsibility |
//! | --- | --- |
//! | [`cli`] | Clap argument model only (no work, no IO). |
//! | [`runtime`] | Command dispatch and human/JSON output. |
//! | [`config`] | JSONC config, relative paths, `env://`/`file://` secrets. |
//! | [`paths`] | Environment-variable registry and lexical path resolution. |
//! | [`store`] | SQLite shards, vectors, search, profiles, prompts. |
//! | [`embedding`] | Remote, local ONNX and deterministic hash backends. |
//! | [`privacy`] | Fail-closed `<private>` stripping and credential redaction. |
//! | [`install`] | Comment-preserving edits to OpenCode's `plugins` array. |
//!
//! # Compatibility contract
//!
//! The on-disk layout deliberately matches the original plugin:
//!
//! ```text
//! {storage}/metadata.db
//! {storage}/{users|projects}/{scope}_{hash16}_shard_{n}.db
//! ```
//!
//! Shard tables and the raw little-endian `f32` vector BLOB format are part of
//! that contract. Most of the "weird" details are explained in
//! [`store::vectors`], [`paths`] and the repository's `docs/INTERNALS.md`.
//!
//! # Example
//!
//! Validation helpers are pure and safe to call from any thread:
//!
//! ```
//! use opencode_mem::input::{validate_days, validate_limit, validate_threshold};
//!
//! assert_eq!(validate_threshold(0.75, "threshold").unwrap(), 0.75);
//! assert_eq!(validate_limit(5, "limit", 100).unwrap(), 5);
//! assert_eq!(validate_days(30, "days").unwrap(), 30);
//! assert!(validate_threshold(2.0, "threshold").is_err());
//! ```
//!
//! Lexical path resolution works even for paths that do not exist yet:
//!
//! ```
//! use opencode_mem::paths::resolve_path_with;
//!
//! let base = std::env::current_dir().unwrap();
//! let home = base.join("home");
//! let resolved = resolve_path_with("~/memory", &home, &base).unwrap();
//! assert_eq!(resolved, home.join("memory"));
//! ```

#![allow(dead_code)]

pub mod capture;
pub mod cleanup;
pub mod cli;
pub mod config;
pub mod dedup;
pub mod dream;
pub mod embedding;
pub mod error;
pub mod help;
pub mod input;
pub mod install;
pub mod llm;
pub mod logging;
pub mod maintenance;
pub mod markdown;
pub mod paths;
pub mod portability;
pub mod privacy;
pub mod render;
pub mod runtime;
pub mod store;
pub mod tags;
