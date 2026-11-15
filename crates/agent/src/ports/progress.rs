//! Where a run reports what it is doing (ADR 0016): a fixed label per step, never tool
//! arguments, results or model text. The worker publishes the steps; evals pass no sink.

/// One step: a label from `coworker_core::progress`, numbered from 1 within the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProgressStep {
    pub label: &'static str,
    pub seq: u32,
}

/// The sink a run reports to, if any. It must return at once: the run never waits for it.
pub type Progress<'a> = Option<&'a (dyn Fn(ProgressStep) + Send + Sync)>;
