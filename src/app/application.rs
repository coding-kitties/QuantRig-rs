use super::{
    AppContainer, BacktestDateRange, BacktestError, BacktestResult, BacktestingModule, Result,
    Strategy, Study, TradingSession, TradingStorage, Universe,
};
use crate::domain::market_data::OhlcvDataProvider;
use crate::services::market_data::{DataProviderService, PreparedMarketData};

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
    /// Storage for standalone trading sessions. Defaults to `trading.sqlite3`
    /// in the working directory and is only opened on a session request.
    pub trading_storage: TradingStorage,
}

/// Creates an [`App`] with the engine and standalone trading storage selected by `config`.
pub fn create_app(config: AppConfig) -> App {
    let backtesting = match config.backtest_mode {
        BacktestMode::Vector => BacktestingModule::new(),
        BacktestMode::EventDriven => BacktestingModule::event_driven(),
    };
    App {
        container: AppContainer::with_bindings(backtesting, config.trading_storage),
        data_provider: None,
    }
}

/// Primary entry point for running backtests and starting simulated trading sessions.
pub struct App {
    container: AppContainer,
    data_provider: Option<Box<dyn OhlcvDataProvider>>,
}

impl App {
    /// Registers the historical OHLCV provider used by this app's backtests.
    ///
    /// The current single-source runner rejects a second registration.
    pub fn add_data_provider(&mut self, provider: impl OhlcvDataProvider + 'static) -> Result<()> {
        if self.data_provider.is_some() {
            return Err(BacktestError::InvalidInput(
                "a backtest data provider is already registered",
            ));
        }
        self.data_provider = Some(Box::new(provider));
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
            data_provider: None,
        }
    }

    /// Runs `strategy` with the settings in `study`, using the registered provider.
    ///
    /// Returns fills, equity, and decision traces. Reports a missing provider
    /// and propagates errors from data preparation, the engine, or the strategy.
    pub fn run_backtest(&self, strategy: &dyn Strategy, study: &Study) -> Result<BacktestResult> {
        let data = self.load_study_data(study)?;
        self.container.backtester(&data).run(strategy, study)
    }

    /// Runs `strategies` independently, in input order, against one data load for `study`.
    ///
    /// Returns one result per strategy, or an error if the list is empty,
    /// data preparation fails, or any strategy run fails.
    pub fn run_backtests(
        &self,
        strategies: &[&dyn Strategy],
        study: &Study,
    ) -> Result<Vec<BacktestResult>> {
        if strategies.is_empty() {
            return Err(BacktestError::InvalidInput(
                "at least one strategy is required",
            ));
        }
        let data = self.load_study_data(study)?;
        let backtester = self.container.backtester(&data);
        strategies
            .iter()
            .map(|strategy| backtester.run(*strategy, study))
            .collect()
    }

    fn load_study_data(&self, study: &Study) -> Result<PreparedMarketData> {
        let provider = self
            .data_provider
            .as_deref()
            .ok_or(BacktestError::InvalidInput(
                "register a backtest data provider with App::add_data_provider",
            ))?;
        self.prepare_market_data(provider, &study.universe, study.window.fetch_range()?)
    }

    /// Creates or reopens a simulation using the trading storage selected at app creation.
    ///
    /// `trading_symbol` and `initial_cash` must match when reopening a SQLite
    /// portfolio. Returns an error for invalid configuration or inaccessible storage.
    pub fn trading_session(
        &self,
        trading_symbol: &str,
        initial_cash: f64,
    ) -> Result<TradingSession> {
        self.container.trading_session(trading_symbol, initial_cash)
    }
}
