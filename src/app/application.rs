use super::{
    AppContainer, BacktestDateRange, BacktestError, BacktestResult, BacktestingModule, DataSource,
    Result, RunConfiguration, Strategy, TradingStorage, Universe,
};
use crate::domain::data_provider::DataProvider;
use crate::domain::market_data::OhlcvDataProvider;
use crate::services::market_data::{DataProviderService, PreparedMarketData};

/// Selects when backtest intents execute.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BacktestMode {
    /// Executes at the signal bar's close.
    #[default]
    Vector,
    /// Executes at the next candle open, or next close on close-only feeds.
    EventDriven,
}

/// Configuration for the application entry point.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppConfig {
    /// Engine used by [`App::run_backtest`].
    pub backtest_mode: BacktestMode,
    /// Shared portfolio storage, opened lazily on the first service request.
    pub trading_storage: TradingStorage,
}

/// Creates an [`App`] with the engine and standalone trading storage selected by `config`.
pub fn create_app(config: AppConfig) -> App {
    App {
        container: AppContainer::from_config(config),
        execution_source: None,
    }
}

/// Configures market data and runs backtests without exposing internal services.
pub struct App {
    container: AppContainer,
    execution_source: Option<DataSource>,
}

impl App {
    /// Screen each strategy after every independent window, then filter complete histories.
    pub fn run_backtest_windows(
        &self,
        strategies: &[&dyn Strategy],
        studies: &[super::Study],
        settings: &super::BacktestRunConfiguration,
        window_filter: impl Fn(&BacktestResult) -> bool,
        final_filter: impl Fn(&[BacktestResult]) -> bool,
    ) -> Result<Vec<Vec<BacktestResult>>> {
        crate::services::backtesting::run_windows(
            strategies,
            studies,
            window_filter,
            final_filter,
            |active, study| self.run_backtests(active, settings.for_study(study)),
        )
    }

    /// Share one event portfolio across distinct instruments on the same candle clock.
    pub fn run_combined_backtest<'a>(
        &self,
        strategies: &[&dyn super::ConfluenceScoringStrategy],
        config: impl Into<RunConfiguration<'a>>,
    ) -> Result<BacktestResult> {
        self.container
            .batch(config.into(), None)?
            .combined(strategies)
    }

    /// Register a default execution feed whose timestamps already represent decisions.
    pub fn add_data_provider(&mut self, provider: impl OhlcvDataProvider + 'static) -> Result<()> {
        self.add_ohlcv_provider("default", provider)
    }

    /// Bind a file, in-memory or exchange adapter by provider identifier.
    pub fn add_ohlcv_provider(
        &mut self,
        id: impl Into<String>,
        provider: impl OhlcvDataProvider + 'static,
    ) -> Result<()> {
        self.container.data_providers.register(id, provider)
    }

    /// Register an adapter that can match multiple source declarations.
    pub fn register_data_provider(
        &mut self,
        id: impl Into<String>,
        priority: i32,
        provider: impl DataProvider + 'static,
    ) -> Result<()> {
        self.container.data_providers.add(id, priority, provider)
    }

    /// Use a named open-stamped candle series for execution at candle close.
    pub fn set_execution_source(&mut self, source: DataSource) -> Result<()> {
        if source.time_frame().is_none() {
            return Err(BacktestError::InvalidInput(
                "execution requires an OHLCV source",
            ));
        }
        self.execution_source = Some(source);
        Ok(())
    }

    /// Loads and validates historical bars for reuse across one or more backtests.
    ///
    /// `range` includes any warm-up history. Propagates source and validation errors.
    pub fn prepare_market_data(
        &self,
        source: &dyn OhlcvDataProvider,
        universe: &Universe,
        range: BacktestDateRange,
    ) -> Result<PreparedMarketData> {
        DataProviderService::prepare(source, universe, range)
    }

    /// Creates an app with custom `backtesting` bindings and default trading storage.
    pub fn with_backtesting(backtesting: BacktestingModule) -> Self {
        Self {
            container: AppContainer::with_backtesting(backtesting),
            execution_source: None,
        }
    }

    /// Runs `strategy` with a study or explicit per-run settings using the registered provider.
    ///
    /// Returns fills, equity, and decision traces. Reports a missing provider
    /// and propagates errors from data preparation, the engine, or the strategy.
    pub fn run_backtest<'a>(
        &self,
        strategy: &dyn Strategy,
        config: impl Into<RunConfiguration<'a>>,
    ) -> Result<BacktestResult> {
        let mut reports = self.run_backtests(&[strategy], config)?;
        Ok(reports.remove(0))
    }

    /// Runs `strategies` independently, in input order, against one data load for the study.
    ///
    /// Returns one result per strategy, or an error if the list is empty,
    /// data preparation fails, or any strategy run fails.
    pub fn run_backtests<'a>(
        &self,
        strategies: &[&dyn Strategy],
        config: impl Into<RunConfiguration<'a>>,
    ) -> Result<Vec<BacktestResult>> {
        self.run_batch(strategies, config)?.into_iter().collect()
    }

    /// Keep individual failures when continuing a sequential batch.
    pub fn run_batch<'a>(
        &self,
        strategies: &[&dyn Strategy],
        config: impl Into<RunConfiguration<'a>>,
    ) -> Result<Vec<Result<BacktestResult>>> {
        self.container
            .batch(config.into(), self.execution_source.as_ref())?
            .sequential(strategies)
    }

    /// Run thread-safe strategies in bounded workers, preserving input order.
    pub fn run_backtests_parallel<'a>(
        &self,
        strategies: &[&(dyn Strategy + Sync)],
        config: impl Into<RunConfiguration<'a>>,
    ) -> Result<Vec<Result<BacktestResult>>> {
        self.container
            .batch(config.into(), self.execution_source.as_ref())?
            .parallel(strategies)
    }
}
