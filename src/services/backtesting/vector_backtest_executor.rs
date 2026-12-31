use super::{ExecutionTiming, execute_native};
use crate::domain::backtesting::{
    BacktestExecutor, BacktestResult, RunConfiguration, TradeRepository,
};
use crate::domain::{Result, models::Bar};
use crate::infrastructure::services::backtesting::InMemoryFillRepository;
use crate::strategies::Strategy;

/// Generate batch signals once and settle each decision at its own close.
pub struct VectorBacktestExecutor;

impl BacktestExecutor for VectorBacktestExecutor {
    fn execute(
        &self,
        config: RunConfiguration<'_>,
        strategy: &dyn Strategy,
        bars: &[Bar],
        repository: &dyn Fn() -> Box<dyn TradeRepository>,
    ) -> Result<BacktestResult> {
        execute_native(
            ExecutionTiming::SignalClose,
            config,
            strategy,
            bars,
            repository,
        )
    }

    fn default_repository(&self) -> Box<dyn TradeRepository> {
        Box::<InMemoryFillRepository>::default()
    }
}
