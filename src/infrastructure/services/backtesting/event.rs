use super::InMemoryFillRepository;
use super::simulation::{ExecutionTiming, run_simulation};
use crate::domain::Result;
use crate::domain::backtesting::{BacktestEngine, BacktestResult, RunConfiguration, Study};
use crate::domain::models::Bar;
use crate::strategies::Strategy;

/// A single-position engine that evaluates strategies in chronological order.
///
/// At each in-window close, it settles the previous bar's intent, marks
/// equity, then evaluates the strategy with history through that close and
/// the updated position. Strategy and risk intents are sized and executed
/// at the next available close. Final-bar intents do not fill. Warm-up bars
/// inform signals but cannot queue orders.
pub struct EventBacktestEngine;

impl BacktestEngine for EventBacktestEngine {
    fn run(&self, study: &Study, strategy: &dyn Strategy, bars: &[Bar]) -> Result<BacktestResult> {
        self.run_configured(study.into(), strategy, bars)
    }

    fn run_configured(
        &self,
        config: RunConfiguration<'_>,
        strategy: &dyn Strategy,
        bars: &[Bar],
    ) -> Result<BacktestResult> {
        run_simulation(ExecutionTiming::NextClose, config, strategy, bars, || {
            Box::<InMemoryFillRepository>::default()
        })
    }
}
