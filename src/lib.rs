//! # tauri-ts-generator
//!
//! A CLI tool and library for generating TypeScript bindings from Tauri commands.
//!
//! This crate scans your Rust code for `#[tauri::command]` macros and automatically generates:
//! - **TypeScript interfaces** for your Rust structs and enums.
//! - **TypeScript wrapper functions** to invoke your commands.
//!
//! It is designed to ensure type safety between your Rust backend and TypeScript frontend,
//! reducing boilerplate and runtime errors.
//!
//! ## Features
//!
//! - **Automated Parsing**: Uses `syn` to parse Rust AST.
//! - **Async Support**: Correctly handles `async` commands.
//! - **Type Mapping**: Converts Rust types to their TypeScript equivalents.
//! - **Custom Types**: Supports `struct` and `enum` with `serde` serialization.
//!
//! ## Usage
//!
//! Although primarily used as a CLI tool, you can also use it as a library:
//!
//! ```rust,no_run
//! use tauri_ts_generator::config::Config;
//! use tauri_ts_generator::pipeline::Pipeline;
//!
//! fn main() -> anyhow::Result<()> {
//!     let config = Config::default_config();
//!     let pipeline = Pipeline::new(false);
//!     pipeline.run(&config)?;
//!     Ok(())
//! }
//! ```

pub mod cargo_expand;
pub mod cli;
pub mod config;
pub mod diagnostics;
pub mod generator;
pub mod known_types;
pub mod models;
mod output;
pub mod parser;
pub mod pipeline;
pub mod resolver;
pub mod scanner;
pub mod utils;

// Re-export the TS derive macro for user convenience
pub use tauri_ts_generator_derive::TS;
