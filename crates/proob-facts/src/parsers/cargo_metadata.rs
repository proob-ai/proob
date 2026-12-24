//! `cargo metadata --format-version 1`, read for one field: the directory
//! cargo builds in, with the environment and every cargo config applied.
use crate::error::ParseError;
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Deserialize)]
struct Metadata {
    target_directory: PathBuf,
}

pub fn parse_target_directory(text: &str) -> Result<PathBuf, ParseError> {
    serde_json::from_str(text)
        .map(|m: Metadata| m.target_directory)
        .map_err(|e| ParseError::Schema(format!("cargo metadata: {e}")))
}
