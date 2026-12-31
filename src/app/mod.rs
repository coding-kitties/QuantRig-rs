//! Application entry point and convenient re-exports for configuring backtests.

mod application;
mod backtesting;
mod container;
mod trading;

pub use crate::domain::backtesting::{
    Backend, BacktestDateRange, BacktestResult, BacktestRunConfiguration, BacktestWindow,
    EventStateBackend, Fill, RunConfiguration, RunReport, ScheduledDeposit, SignalEvent,
    SnapshotInterval, Study, TradeRepository, TradingCost, Universe,
};
use crate::domain::backtesting::{BacktestEngine, DataProvider};
pub use crate::domain::data_provider::{
    CustomDataPoint, DataSet, DataSource, DataType, MissingDataPolicy, TimeFrame,
};
pub use crate::domain::models::{
    Bar, Execution, Order, OrderDetails, OrderId, OrderRequest, OrderSide, OrderStatus, OrderType,
    Portfolio, PortfolioSnapshot, Position, PositionSnapshot, RiskRule, Trade, TradeRiskLevel,
    TradeSide, TradeStatus, TradeStopLoss, TradeTakeProfit,
};
pub use crate::domain::{BacktestError, Result};
use crate::services::backtesting::VectorBacktestExecutor;
use crate::services::backtesting::run_backtest;
pub use crate::services::market_data::StrategyData;
pub use crate::strategies::{
    Comparison, ConfluenceScoreConfig, ConfluenceScoringEngine, ConfluenceScoringStrategy,
    DecisionTrace, DelayMode, GateDecision, GroupAggregation, GroupScore, IndicatorConfig,
    IndicatorExecution, IndicatorOutputs, IndicatorRule, IndicatorValue, LongRules, LookbackScope,
    PositionSize, ReadinessPolicy, RuleDecision, ScalingRules, Schedule, ScoreExpression, Signal,
    SignalIntent, SignalSeries, SignalSide, StopLoss, Strategy, StrategyContext,
};
pub use application::{App, AppConfig, BacktestMode, create_app};
pub use backtesting::BacktestingModule;
pub use container::AppContainer;
pub use trading::TradingStorage;

/// Lower-level runner that pairs a data provider with a backtest engine.
///
/// Use [`App`] for application-level backtesting with configured dependencies.
pub struct Backtester<P, E = VectorBacktestExecutor> {
    data: P,
    engine: E,
}

impl<P: DataProvider> Backtester<P> {
    /// Creates a backtester that loads bars from `data` and executes them with
    /// the default [`VectorBacktestExecutor`].
    pub fn new(data: P) -> Self {
        Self::with_engine(data, VectorBacktestExecutor)
    }
}

impl<P: DataProvider, E: BacktestEngine> Backtester<P, E> {
    /// Creates a backtester using `data` to load bars and `engine` to simulate
    /// trades. Both dependencies are supplied by the caller.
    pub fn with_engine(data: P, engine: E) -> Self {
        Self { data, engine }
    }

    /// Runs `strategy` with a study or explicit per-run settings.
    ///
    /// Returns the fills, equity curve, and decision traces.
    ///
    /// # Errors
    /// Propagates errors from the data provider, engine, or strategy.
    pub fn run<'a>(
        &self,
        strategy: &dyn Strategy,
        config: impl Into<RunConfiguration<'a>>,
    ) -> Result<BacktestResult> {
        run_backtest(config, strategy, &self.data, &self.engine)
    }
}
