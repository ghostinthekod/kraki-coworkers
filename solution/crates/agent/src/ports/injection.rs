//! A prompt-injection scorer (ADR 0008, P2-02). Flag only: a high score marks content as
//! untrusted and warns the person; it never blocks.

/// Scores text for injection, P(INJECTION) in [0, 1]. Synchronous and CPU-bound: callers run it
/// off the async runtime.
pub trait InjectionScorer: Send + Sync {
    /// Scores at or above this flag the text.
    fn threshold(&self) -> f32;
    fn score(&self, text: &str) -> anyhow::Result<f32>;
}
