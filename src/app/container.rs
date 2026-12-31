//! Application-wide composition root for QuantRig.

use std::cell::OnceCell;
use std::sync::Arc;

use shaku::{HasComponent, module};

use super::backtesting::{BacktestingBindings, BacktestingModule, EngineBinding};
use super::{AppConfig, BacktestMode, Backtester, TradingStorage};
use crate::domain::Result;
use crate::domain::backtesting::{
    BacktestEngine, BacktestResult, DataProvider, RunConfiguration, Study,
};
use crate::domain::models::Bar;
use crate::domain::repositories::RepositoryProvider;
use crate::infrastructure::repositories::Repositories;
use crate::services::market_data::DataProviderIndex;
use crate::services::trading::{
    OrderService, PortfolioService, PortfolioSnapshotService, PositionService,
    PositionSnapshotService, TradeService,
};
use crate::strategies::Strategy;

module! {
    AppBindings {
        components = [],
        providers = [],

        use BacktestingBindings {
            components = [dyn EngineBinding],
            providers = []
        }
    }
}

/// Application container that composes feature modules and exposes entry points.
///
/// Standalone services borrow the same repositories. Backtests own isolated stores.
pub struct AppContainer {
    pub(super) data_providers: DataProviderIndex<'static>,
    bindings: AppBindings,
    storage: TradingStorage,
    repositories: OnceCell<Repositories>,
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

    /// Resolve the configured engine without opening standalone portfolio storage.
    pub fn from_config(config: AppConfig) -> Self {
        let backtesting = match config.backtest_mode {
            BacktestMode::Vector => BacktestingModule::new(),
            BacktestMode::EventDriven => BacktestingModule::event_driven(),
        };
        Self::with_bindings(backtesting, config.trading_storage)
    }

    fn with_bindings(backtesting: BacktestingModule, storage: TradingStorage) -> Self {
        Self {
            data_providers: DataProviderIndex::default(),
            bindings: AppBindings::builder(Arc::new(backtesting.0)).build(),
            storage,
            repositories: OnceCell::new(),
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

    pub(super) fn batch<'a>(
        &'a self,
        config: RunConfiguration<'a>,
        source: Option<&'a super::DataSource>,
    ) -> Result<crate::services::backtesting::BatchExecutor<'a>> {
        crate::services::backtesting::BatchExecutor::new(
            config,
            &self.data_providers,
            source,
            self.bindings.resolve_ref() as &dyn EngineBinding,
        )
    }

    // Delay file access until a standalone service is requested. Failed opens can retry.
    fn repositories(&self) -> Result<&dyn RepositoryProvider> {
        if let Some(repositories) = self.repositories.get() {
            return Ok(repositories);
        }
        let repositories = match &self.storage {
            TradingStorage::InMemory => Repositories::in_memory(),
            TradingStorage::Sqlite { path } => Repositories::open_sqlite(path)?,
        };
        Ok(self.repositories.get_or_init(|| repositories))
    }

    fn for_portfolio(&self, id: u64) -> Result<&dyn RepositoryProvider> {
        let repositories = self.repositories()?;
        repositories.portfolios().get(id)?;
        Ok(repositories)
    }

    pub fn portfolio_service(&self) -> Result<PortfolioService<'_>> {
        Ok(PortfolioService::new(self.repositories()?))
    }

    pub fn order_service(&self, id: u64) -> Result<OrderService<'_>> {
        Ok(OrderService::new(self.for_portfolio(id)?, id))
    }

    pub fn trade_service(&self, id: u64) -> Result<TradeService<'_>> {
        Ok(TradeService::new(self.for_portfolio(id)?, id))
    }

    pub fn position_service(&self, id: u64) -> Result<PositionService<'_>> {
        Ok(PositionService::new(self.for_portfolio(id)?, id))
    }

    pub fn portfolio_snapshot_service(&self, id: u64) -> Result<PortfolioSnapshotService<'_>> {
        Ok(PortfolioSnapshotService::new(self.for_portfolio(id)?, id))
    }

    pub fn position_snapshot_service(&self, id: u64) -> Result<PositionSnapshotService<'_>> {
        Ok(PositionSnapshotService::new(self.for_portfolio(id)?, id))
    }
}

struct ResolvedEngine(Arc<dyn EngineBinding>);

impl BacktestEngine for ResolvedEngine {
    fn run(&self, study: &Study, strategy: &dyn Strategy, bars: &[Bar]) -> Result<BacktestResult> {
        self.0.run(study, strategy, bars)
    }

    fn run_configured(
        &self,
        config: RunConfiguration<'_>,
        strategy: &dyn Strategy,
        bars: &[Bar],
    ) -> Result<BacktestResult> {
        self.0.run_configured(config, strategy, bars)
    }
}
