//! Orchestration for loading data and executing a backtest.

use crate::domain::Result;
use crate::domain::backtesting::{BacktestEngine, BacktestResult, DataProvider, RunConfiguration};
use crate::strategies::{ConfluenceScoringEngine, Strategy};

/// Loads the bars for a study and passes them to the selected engine.
///
/// # Arguments
/// - `config`: Study with optional per-run settings.
/// - `strategy`: Rules that generate signals or intents during the run.
/// - `data`: Provider that supplies bars for the study.
/// - `engine`: Simulator that executes the strategy on those bars.
///
/// # Returns
/// The engine's backtest result, including fills, equity, and diagnostics.
///
/// # Errors
/// Propagates data loading and execution errors.
pub fn run_backtest<'a>(
    config: impl Into<RunConfiguration<'a>>,
    strategy: &dyn Strategy,
    data: &dyn DataProvider,
    engine: &dyn BacktestEngine,
) -> Result<BacktestResult> {
    let config = config.into();
    let study = config.study;
    let bars = data.bars(&study.universe, study.window.train_range)?;
    if let Some(definition) = strategy.confluence_definition() {
        let mut scoring = ConfluenceScoringEngine::compile(definition, Some(&study.universe))?;
        scoring.prepare(bars, None)?;
        return engine.run_configured(config, &scoring, bars);
    }
    engine.run_configured(config, strategy, bars)
}
