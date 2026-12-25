//! Dependency wiring for the default backtesting pipeline.

use std::sync::Arc;

use shaku::{Component, Interface, module};

use crate::domain::Result;
use crate::domain::backtesting::{BacktestEngine, BacktestResult, Study, TradeRepository};
use crate::domain::models::Bar;
use crate::infrastructure::services::backtesting::{
    ExecutionTiming, InMemoryTradeRepository, run_simulation,
};
use crate::services::trading::TradingSession;
use crate::strategies::Strategy;

trait TradeRepositoryFactory: Interface {
    fn create(&self) -> Box<dyn TradeRepository>;
}

impl<F> TradeRepositoryFactory for F
where
    F: Fn() -> Box<dyn TradeRepository> + Send + Sync + 'static,
{
    fn create(&self) -> Box<dyn TradeRepository> {
        self()
    }
}

#[derive(Component)]
#[shaku(interface = TradeRepositoryFactory)]
struct InMemoryTradeRepositoryFactory;

impl TradeRepositoryFactory for InMemoryTradeRepositoryFactory {
    fn create(&self) -> Box<dyn TradeRepository> {
        Box::<InMemoryTradeRepository>::default()
    }
}

module! {
    pub(super) BacktestingBindings {
        components = [InMemoryTradeRepositoryFactory, InMemorySessionFactory, RunScopedEngine],
        providers = []
    }
}

/// Dependency bindings for the backtesting feature.
///
/// The default engine creates a fresh trade repository per simulation.
pub struct BacktestingModule(pub(super) BacktestingBindings);

impl Default for BacktestingModule {
    fn default() -> Self {
        Self::new()
    }
}

impl BacktestingModule {
    /// Builds the default vector engine with in-memory trade storage.
    pub fn new() -> Self {
        Self(BacktestingBindings::builder().build())
    }

    /// Builds the event-driven engine with in-memory trade storage.
    ///
    /// Strategy and risk intents execute at the next available bar close.
    pub fn event_driven() -> Self {
        Self(
            BacktestingBindings::builder()
                .with_component_parameters::<RunScopedEngine>(RunScopedEngineParameters {
                    timing: ExecutionTiming::NextClose,
                })
                .build(),
        )
    }

    /// Configures the vector engine with a custom repository factory for
    /// strategy-facing fills. Accounting still uses the run-local ledger.
    ///
    /// `factory` must return a new, empty repository for each simulation.
    pub fn with_trade_repository(
        factory: impl Fn() -> Box<dyn TradeRepository> + Send + Sync + 'static,
    ) -> Self {
        Self(
            BacktestingBindings::builder()
                .with_component_override::<dyn TradeRepositoryFactory>(Box::new(factory))
                .build(),
        )
    }

    /// Replaces the default engine with `engine`. Its own dependencies and
    /// run-local state are managed by the caller or engine implementation.
    pub fn with_engine(engine: impl BacktestEngine + Send + Sync + 'static) -> Self {
        Self(
            BacktestingBindings::builder()
                .with_component_override::<dyn EngineBinding>(Box::new(engine))
                .build(),
        )
    }
}

pub(super) trait EngineBinding: BacktestEngine + Interface {}

impl<E: BacktestEngine + Interface> EngineBinding for E {}

trait SessionFactory: Interface {
    fn create(&self, trading_symbol: &str, initial_cash: f64) -> Result<TradingSession>;
}

#[derive(Component)]
#[shaku(interface = SessionFactory)]
struct InMemorySessionFactory;

impl SessionFactory for InMemorySessionFactory {
    fn create(&self, trading_symbol: &str, initial_cash: f64) -> Result<TradingSession> {
        TradingSession::new(trading_symbol, initial_cash)
    }
}

#[derive(Component)]
#[shaku(interface = EngineBinding)]
struct RunScopedEngine {
    #[shaku(inject)]
    repository: Arc<dyn TradeRepositoryFactory>,
    #[shaku(inject)]
    sessions: Arc<dyn SessionFactory>,
    #[shaku(default = ExecutionTiming::SignalClose)]
    timing: ExecutionTiming,
}

impl BacktestEngine for RunScopedEngine {
    fn run(&self, study: &Study, strategy: &dyn Strategy, bars: &[Bar]) -> Result<BacktestResult> {
        run_simulation(
            self.timing,
            study,
            strategy,
            bars,
            |study| {
                self.sessions
                    .create(&study.universe.trading_symbol, study.initial_capital)
            },
            || self.repository.create(),
        )
    }
}
