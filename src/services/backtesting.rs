//! Orchestration for loading data and executing a backtest.

pub mod backtest_resource_monitor;
mod batch;
pub mod event_backtest_executor;
mod reporting;
mod storage;
mod strategy_data;
pub mod vector_backtest_executor;
use crate::domain::backtesting::TradeRepository;
use crate::domain::{BacktestError, models::Bar};
use crate::infrastructure::services::backtesting::{ExecutionTiming, run_simulation};
pub use backtest_resource_monitor::BacktestResourceMonitor;
pub(crate) use batch::BatchExecutor;
pub(crate) use batch::run_windows;
pub use event_backtest_executor::EventBacktestExecutor;
pub use storage::{SignalRecord, load_run_reports, load_signals, load_study, merge_study};
pub use vector_backtest_executor::VectorBacktestExecutor;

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
    BacktestResourceMonitor::new(config.settings)?.require(0)?;
    let study = config.study;
    let bars = data.bars(&study.universe, study.window.train_range)?;
    let config = RunConfiguration {
        candles: data.execution_candles(),
        ..config
    };
    if let Some(definition) = strategy.confluence_definition() {
        let mut scoring = ConfluenceScoringEngine::compile(definition, Some(&study.universe))?;
        scoring.prepare(bars, None)?;
        return engine.run_configured(config, &scoring, bars);
    }
    engine.run_configured(config, strategy, bars)
}

fn execute_native(
    timing: ExecutionTiming,
    config: RunConfiguration<'_>,
    strategy: &dyn Strategy,
    bars: &[Bar],
    repository: &dyn Fn() -> Box<dyn TradeRepository>,
) -> Result<BacktestResult> {
    let settings = config.settings;
    let mut monitor = BacktestResourceMonitor::new(settings)?;
    monitor.require(0)?;
    if timing == ExecutionTiming::SignalClose && settings.capture_run_reports {
        return Err(BacktestError::InvalidInput(
            "iteration reports require event execution",
        ));
    }
    let storage = storage::RunStorage::new(timing, config, strategy, bars);
    if let Some(result) = storage.resume()? {
        return Ok(result);
    }
    let mut signals = settings
        .signal_storage_directory
        .as_ref()
        .map(|_| Vec::new());
    let mut result = run_simulation(
        timing,
        config,
        strategy,
        bars,
        repository,
        &mut monitor,
        signals.as_mut(),
    )?;
    monitor.require(0)?;
    storage.save(&mut result, signals.as_deref())?;
    Ok(result)
}
