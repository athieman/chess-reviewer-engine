//! Analysis layer: move classification, tactics recognition, and
//! plain-language explanations on top of the Stockfish-backed board.

pub mod book;
pub mod classification;
pub mod explainer;
pub mod material;
pub mod pgn;
pub mod pipeline;
pub mod position_cache;
pub mod tactics;