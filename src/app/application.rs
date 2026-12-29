use super::strategy_data::WithData;
use super::{
    AppContainer, BacktestDateRange, BacktestError, BacktestResult, BacktestingModule, DataSource,
    Result, RunConfiguration, Strategy, TradingStorage, Universe,
};
use crate::domain::data_provider::DataProvider;
use crate::domain::market_data::OhlcvDataProvider;
use crate::services::market_data::{
    DataProviderService, PreparedMarketData, PreparedMarketDataContext,
};
use crate::strategies::ConfluenceScoringEngine;

/// Selects when backtest intents execute.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BacktestMode {
    /// Executes at the signal bar's close.
    #[default]
    Vector,
    /// Executes at the next available bar's close.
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
        if strategies.is_empty() {
            return Err(BacktestError::InvalidInput(
                "at least one strategy is required",
            ));
        }
        let config = config.into();
        let study = config.study;
        let range = study.window.fetch_range()?;
        let providers = &self.container.data_providers;
        let mut cache = PreparedMarketDataContext::new(providers, usize::MAX)?;
        let mut default_data = None;
        strategies
            .iter()
            .map(|strategy| {
                let mut scoring = strategy
                    .confluence_definition()
                    .map(|definition| {
                        ConfluenceScoringEngine::compile(definition, Some(&study.universe))
                    })
                    .transpose()?;
                let (sources, selected) = if let Some(engine) = &scoring {
                    let selected = engine.execution_source();
                    if self
                        .execution_source
                        .as_ref()
                        .is_some_and(|explicit| explicit != selected)
                    {
                        return Err(BacktestError::InvalidInput(
                            "execution source conflicts with strategy schedule",
                        ));
                    }
                    (engine.data_sources(), Some(selected))
                } else {
                    let mut sources = strategy.data_sources();
                    sources.extend(self.execution_source.iter().cloned());
                    (sources, self.execution_source.as_ref())
                };
                let (inputs, execution) =
                    cache.prepare_strategy(&sources, range, &study.universe, selected)?;
                let data = if let Some(id) = execution {
                    inputs.execution_data(&id)?
                } else if let Some(ref data) = default_data {
                    data
                } else {
                    default_data.insert(providers.prepare("default", &study.universe, range)?)
                };
                let backtester = self.container.backtester(data);
                let strategy: &dyn Strategy = if let Some(engine) = &mut scoring {
                    engine.prepare(data.history(), Some(&inputs))?;
                    engine
                } else {
                    *strategy
                };
                backtester.run(
                    &WithData {
                        strategy,
                        data: &inputs,
                    },
                    config,
                )
            })
            .collect()
    }
}
