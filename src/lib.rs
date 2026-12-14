//! Castling swaps large folders between a Windows PC and an Android phone.
//!
//! The rule the whole crate is built around: an original is deleted only after
//! its copy has been read back and matched by SHA-256, and only after that fact
//! has been written to disk.

pub mod adb;
pub mod engine;
pub mod error;
pub mod library;
pub mod meter;
pub mod model;
pub mod pc;
pub mod plan;
pub mod ui;
