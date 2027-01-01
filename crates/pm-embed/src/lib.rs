//! Embedder boundary. M3: fastembed-rs + bge-small-en-v1.5, 384-dim, int8,
//! revision + SHA-256 pinned, locally provisioned. Lexical mode must
//! keep working when weights are missing. Cache by text hash.

pub trait Embedder {
    /// # Errors
    /// Returns an error when local inference is unavailable.
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbedError>;
    fn dim(&self) -> usize;
    fn model_id(&self) -> &str;
}

#[derive(Debug)]
pub struct EmbedError(pub String);

/// Placeholder until the M3 spike. Returns an error so callers fall back to
/// lexical-only search instead of silently pretending to be semantic.
pub struct Unavailable;

impl Embedder for Unavailable {
    fn embed(&self, _text: &str) -> Result<Vec<f32>, EmbedError> {
        Err(EmbedError("embedder not yet implemented (M3)".into()))
    }
    fn dim(&self) -> usize {
        384
    }
    fn model_id(&self) -> &'static str {
        "bge-small-en-v1.5 (pending)"
    }
}
