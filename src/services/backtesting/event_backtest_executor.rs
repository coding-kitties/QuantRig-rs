use super::{ExecutionTiming, execute_native};
use crate::domain::backtesting::{
    BacktestExecutor, BacktestResult, RunConfiguration, TradeRepository,
};
use crate::domain::{Result, models::Bar};
use crate::infrastructure::services::backtesting::InMemoryFillRepository;
use crate::strategies::Strategy;

/// Settle the previous decision at the next open (next close for close-only input)
/// before evaluating the next visible history prefix.
pub struct EventBacktestExecutor;

impl EventBacktestExecutor {
    pub(crate) fn execute_combined(
        &self,
        config: RunConfiguration<'_>,
        inputs: &[crate::domain::backtesting::ExecutionInput<'_>],
        repository: &dyn Fn() -> Box<dyn TradeRepository>,
    ) -> Result<BacktestResult> {
        let mut monitor = super::BacktestResourceMonitor::new(config.settings)?;
        monitor.require(0)?;
        if config.settings.capture_run_reports
            || config.settings.backtest_storage_directory.is_some()
            || config.settings.signal_storage_directory.is_some()
        {
            return Err(crate::domain::BacktestError::InvalidInput(
                "combined runs require in-memory output without single-symbol reports",
            ));
        }
        let result = crate::infrastructure::services::backtesting::simulate(
            ExecutionTiming::NextBar,
            config,
            inputs,
            repository,
            &mut monitor,
            None,
        )?;
        monitor.require(0)?;
        Ok(result)
    }
}

impl BacktestExecutor for EventBacktestExecutor {
    fn execute(
        &self,
        config: RunConfiguration<'_>,
        strategy: &dyn Strategy,
        bars: &[Bar],
        repository: &dyn Fn() -> Box<dyn TradeRepository>,
    ) -> Result<BacktestResult> {
        execute_native(ExecutionTiming::NextBar, config, strategy, bars, repository)
    }

    fn default_repository(&self) -> Box<dyn TradeRepository> {
        Box::<InMemoryFillRepository>::default()
    }
}
