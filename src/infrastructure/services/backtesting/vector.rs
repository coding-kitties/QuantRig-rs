use super::InMemoryFillRepository;
use super::simulation::{ExecutionTiming, run_simulation};
use crate::domain::Result;
use crate::domain::backtesting::{BacktestEngine, BacktestResult, RunConfiguration, Study};
use crate::domain::models::Bar;
use crate::strategies::Strategy;

/// A deterministic single-position engine. Fills occur at the signal bar's
/// close; open positions remain marked to market at the window's end.
///
/// Bars must be strictly ordered and end no later than the study window.
/// Prices must be finite and satisfy `0 < low <= close <= high`, including
/// on warm-up bars. No orders are filled before the start of the window.
pub struct VectorBacktestEngine;

impl BacktestEngine for VectorBacktestEngine {
    fn run(&self, study: &Study, strategy: &dyn Strategy, bars: &[Bar]) -> Result<BacktestResult> {
        self.run_configured(study.into(), strategy, bars)
    }

    fn run_configured(
        &self,
        config: RunConfiguration<'_>,
        strategy: &dyn Strategy,
        bars: &[Bar],
    ) -> Result<BacktestResult> {
        run_simulation(ExecutionTiming::SignalClose, config, strategy, bars, || {
            Box::<InMemoryFillRepository>::default()
        })
    }
}
