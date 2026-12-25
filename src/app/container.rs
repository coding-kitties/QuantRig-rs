//! Application-wide composition root for QuantRig.

use std::sync::Arc;

use shaku::{HasComponent, module};

use super::backtesting::{BacktestingBindings, BacktestingModule, EngineBinding};
use super::trading::{
    ConfiguredTradingSessions, ConfiguredTradingSessionsParameters, TradingSessionFactory,
};
use super::{Backtester, TradingStorage};
use crate::domain::Result;
use crate::domain::backtesting::{BacktestEngine, BacktestResult, DataProvider, Study};
use crate::domain::models::Bar;
use crate::services::trading::TradingSession;
use crate::strategies::Strategy;

module! {
    AppBindings {
        components = [ConfiguredTradingSessions],
        providers = [],

        use BacktestingBindings {
            components = [dyn EngineBinding],
            providers = []
        }
    }
}

/// Application container that composes feature modules and exposes entry points.
///
/// The container holds dependency bindings, not per-run execution state.
pub struct AppContainer {
    bindings: AppBindings,
}

impl Default for AppContainer {
    fn default() -> Self {
        Self::new()
    }
}

impl AppContainer {
    /// Builds the application with its default feature bindings.
    pub fn new() -> Self {
        Self::with_backtesting(BacktestingModule::new())
    }

    /// Builds the application using `backtesting` and the default trading storage.
    pub fn with_backtesting(backtesting: BacktestingModule) -> Self {
        Self::with_bindings(backtesting, TradingStorage::default())
    }

    pub(super) fn with_bindings(backtesting: BacktestingModule, storage: TradingStorage) -> Self {
        Self {
            bindings: AppBindings::builder(Arc::new(backtesting.0))
                .with_component_parameters::<ConfiguredTradingSessions>(
                    ConfiguredTradingSessionsParameters { storage },
                )
                .build(),
        }
    }

    /// Creates a backtester using `data` and the engine bound by the feature module.
    ///
    /// The provider may borrow input bars; the container does not store it.
    pub fn backtester<P: DataProvider>(
        &self,
        data: P,
    ) -> Backtester<P, impl BacktestEngine + Send + Sync + use<P>> {
        Backtester::with_engine(data, ResolvedEngine(self.bindings.resolve()))
    }

    /// Creates or reopens a simulation portfolio through the configured trading storage.
    ///
    /// `initial_cash` is denominated in `trading_symbol`. Returns an error if
    /// the quote symbol or initial balance is invalid or the configured storage cannot open.
    pub fn trading_session(
        &self,
        trading_symbol: &str,
        initial_cash: f64,
    ) -> Result<TradingSession> {
        let factory: &dyn TradingSessionFactory = self.bindings.resolve_ref();
        factory.create(trading_symbol, initial_cash)
    }
}

struct ResolvedEngine(Arc<dyn EngineBinding>);

impl BacktestEngine for ResolvedEngine {
    fn run(&self, study: &Study, strategy: &dyn Strategy, bars: &[Bar]) -> Result<BacktestResult> {
        self.0.run(study, strategy, bars)
    }
}
