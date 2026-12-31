//! Contract shared by native execution policies and the application engine adapter.

use super::{BacktestEngine, BacktestResult, RunConfiguration, Strategy, Study, TradeRepository};
use crate::domain::{Result, models::Bar};

pub trait BacktestExecutor {
    /// One isolated execution. The fill factory must not be called on a checkpoint hit.
    fn execute(
        &self,
        config: RunConfiguration<'_>,
        strategy: &dyn Strategy,
        bars: &[Bar],
        repository: &dyn Fn() -> Box<dyn TradeRepository>,
    ) -> Result<BacktestResult>;

    fn default_repository(&self) -> Box<dyn TradeRepository>;
}

impl<E: BacktestExecutor> BacktestEngine for E {
    fn run(&self, study: &Study, strategy: &dyn Strategy, bars: &[Bar]) -> Result<BacktestResult> {
        self.run_configured(study.into(), strategy, bars)
    }

    fn run_configured(
        &self,
        config: RunConfiguration<'_>,
        strategy: &dyn Strategy,
        bars: &[Bar],
    ) -> Result<BacktestResult> {
        self.execute(config, strategy, bars, &|| self.default_repository())
    }
}
