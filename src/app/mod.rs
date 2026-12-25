//! Application entry point and convenient re-exports for configuring backtests.

mod application;
mod backtesting;
mod container;
mod trading;

pub use crate::domain::backtesting::{
    BacktestDateRange, BacktestResult, BacktestWindow, Fill, Study, TradeRepository, Universe,
};
use crate::domain::backtesting::{BacktestEngine, DataProvider};
pub use crate::domain::models::{
    Bar, Execution, Order, OrderId, OrderRequest, OrderSide, OrderStatus, OrderType, Portfolio,
    Position, Trade, TradeSide, TradeStatus,
};
pub use crate::domain::{BacktestError, Result};
use crate::infrastructure::services::backtesting::VectorBacktestEngine;
use crate::services::backtesting::run_backtest;
pub use crate::services::trading::{OrderService, PositionService, TradeService, TradingSession};
pub use crate::strategies::{
    Comparison, ConfluenceScoreConfig, ConfluenceScoringStrategy, DecisionTrace, DelayMode,
    GateDecision, GroupAggregation, GroupScore, IndicatorConfig, IndicatorOutputs, IndicatorRule,
    IndicatorValue, LongRules, LookbackScope, ReadinessPolicy, RuleDecision, ScalingRules,
    ScoreExpression, Signal, SignalIntent, SignalSeries, SignalSide, StopLoss, Strategy,
    StrategyContext,
};
pub use application::{App, AppConfig, BacktestMode, create_app};
pub use backtesting::BacktestingModule;
pub use container::AppContainer;
pub use trading::TradingStorage;

/// Lower-level runner that pairs a data provider with a backtest engine.
///
/// Use [`App`] for application-level backtesting with configured dependencies.
pub struct Backtester<P, E = VectorBacktestEngine> {
    data: P,
    engine: E,
}

impl<P: DataProvider> Backtester<P> {
    /// Creates a backtester that loads bars from `data` and executes them with
    /// the default [`VectorBacktestEngine`].
    pub fn new(data: P) -> Self {
        Self::with_engine(data, VectorBacktestEngine)
    }
}

impl<P: DataProvider, E: BacktestEngine> Backtester<P, E> {
    /// Creates a backtester using `data` to load bars and `engine` to simulate
    /// trades. Both dependencies are supplied by the caller.
    pub fn with_engine(data: P, engine: E) -> Self {
        Self { data, engine }
    }

    /// Runs `strategy` against the market, window, and capital in `study`.
    ///
    /// Returns the fills, equity curve, and decision traces.
    ///
    /// # Errors
    /// Propagates errors from the data provider, engine, or strategy.
    pub fn run(&self, strategy: &dyn Strategy, study: &Study) -> Result<BacktestResult> {
        run_backtest(study, strategy, &self.data, &self.engine)
    }
}
