//! Orchestration for loading data and executing a backtest.

use crate::domain::Result;
use crate::domain::backtesting::{BacktestEngine, BacktestResult, DataProvider, Study};
use crate::strategies::Strategy;

/// Loads the bars for a study and passes them to the selected engine.
///
/// # Arguments
/// - `study`: Universe, date window, and starting capital.
/// - `strategy`: Rules that generate signals or intents during the run.
/// - `data`: Provider that supplies bars for the study.
/// - `engine`: Simulator that executes the strategy on those bars.
///
/// # Returns
/// The engine's backtest result, including fills, equity, and diagnostics.
///
/// # Errors
/// Propagates data loading and execution errors.
pub fn run_backtest(
    study: &Study,
    strategy: &dyn Strategy,
    data: &dyn DataProvider,
    engine: &dyn BacktestEngine,
) -> Result<BacktestResult> {
    let bars = data.bars(&study.universe, study.window.train_range)?;
    engine.run(study, strategy, bars)
}
