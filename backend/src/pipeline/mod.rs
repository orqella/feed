// Phase 1 lands the primitives before the runner and UI consume them. They are
// exercised by unit tests now and wired in during the next phases.
#![allow(dead_code)]

pub mod budget;
pub mod filter;
pub mod mapping;
pub mod path;
pub mod schema;
pub mod template;
pub mod templates;
pub mod transform;

/// Errors raised by pipeline primitives before they are converted into an
/// adapter error. Keeping this separate keeps path/template/filter code
/// independent of the source registry.
#[derive(Debug, thiserror::Error)]
pub enum PipelineError {
    #[error("invalid pipeline: {0}")]
    Invalid(String),
    #[error("invalid template: {0}")]
    Template(String),
    #[error("invalid path: {0}")]
    Path(String),
    #[error("invalid filter: {0}")]
    Filter(String),
    #[error("invalid transform: {0}")]
    Transform(String),
}
