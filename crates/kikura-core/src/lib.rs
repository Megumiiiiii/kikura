//! Kikura core — whole-archive long-context analysis for podcasts and video.
//!
//! Pipeline: ingest -> pack -> analyze (SubQ Savant, one request) -> verify
//! (deterministic) -> RAG ablation -> showcase JSON.

pub mod analyze;
pub mod ingest;
pub mod model;
pub mod pack;
pub mod provider;
pub mod rag;
pub mod showcase;
pub mod token;
pub mod verify;

pub use model::*;
