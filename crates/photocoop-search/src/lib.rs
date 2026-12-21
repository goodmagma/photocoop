//! Finds photos by a description ("a dog on the beach"). A model, EmbeddingGemma 2, turns each
//! picture into 768 numbers, once; a description becomes 768 numbers too, and the pictures
//! whose numbers point the same way are those that show it.
//!
//! Everything runs on this computer: this crate opens no network connection. The files of the
//! model are read from a folder.
//!
//! Windows only for now: on the other systems this crate is empty.

#![cfg(windows)]

mod graph;
mod model;
mod picture;

use std::path::PathBuf;

pub use model::{Device, Model};
pub use picture::{Detail, Picture};

/// The numbers of a picture or of a description, of length 1 as a vector.
pub type Vector = Vec<f32>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the model: {0}")]
    Runtime(#[from] ort::Error),
    #[error("cannot read {0}")]
    File(PathBuf),
    #[error("Windows has no DirectML to use the graphics card with")]
    NoDirectMl,
    #[error("the words of the model: {0}")]
    Tokenizer(String),
    #[error("the picture is empty or too narrow")]
    Picture,
    #[error("the model gave an unexpected answer")]
    Answer,
}

pub type Result<T> = std::result::Result<T, Error>;

/// How much two vectors point the same way, up to 1.
pub fn likeness(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
