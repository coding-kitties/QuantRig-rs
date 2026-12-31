//! Backtest configuration, results, and interfaces for data and execution.

pub mod backtest_executor;
mod run_configuration;
pub use backtest_executor::BacktestExecutor;
pub use run_configuration::{
    Backend, BacktestRunConfiguration, EventStateBackend, RunConfiguration, ScheduledDeposit,
    TradingCost,
};

use super::models::{Bar, PortfolioSnapshot, PositionSnapshot};
use super::{BacktestError, Result};
use crate::strategies::{DecisionTrace, Signal};
pub use crate::strategies::{LongRules, ScalingRules, StopLoss, Strategy, StrategyContext};

/// Inclusive timestamp bounds in Unix seconds (UTC).
#[derive(Clone, Copy, Debug)]
pub struct BacktestDateRange {
    start: i64,
    end: i64,
}

impl BacktestDateRange {
    /// Returns a range including `start` and `end`, both in Unix seconds (UTC).
    ///
    /// # Errors
    /// Returns [`BacktestError::InvalidInput`] if `start` is not before `end`.
    pub fn new(start: i64, end: i64) -> Result<Self> {
        if start >= end {
            return Err(BacktestError::InvalidInput("range start must precede end"));
        }
        Ok(Self { start, end })
    }

    /// Returns the first included timestamp in Unix seconds.
    pub fn start(self) -> i64 {
        self.start
    }

    /// Returns the last included timestamp in Unix seconds.
    pub fn end(self) -> i64 {
        self.end
    }
}

/// Time window configuration for a study.
#[derive(Debug)]
pub struct BacktestWindow {
    /// Trading window; any earlier bars are available only as warm-up history.
    pub train_range: BacktestDateRange,
    /// Earliest timestamp to fetch for warm-up, or `None` to fetch from the trading start.
    pub warmup_start: Option<i64>,
}

impl BacktestWindow {
    /// Returns the inclusive fetch range, including any requested warm-up.
    pub fn fetch_range(&self) -> Result<BacktestDateRange> {
        let start = self.warmup_start.unwrap_or(self.train_range.start());
        if start > self.train_range.start() {
            return Err(BacktestError::InvalidInput(
                "warm-up start must not follow the trading start",
            ));
        }
        BacktestDateRange::new(start, self.train_range.end())
    }
}

/// Identifies the market and instrument being simulated.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct Universe {
    pub market: String,
    /// Symbol used to match a strategy and its intents to the study.
    pub symbol: String,
    /// Trading identifier, which a provider may use to identify the instrument.
    pub trading_symbol: String,
}

/// Input configuration for one backtest run.
#[derive(Debug)]
pub struct Study {
    pub name: String,
    pub universe: Universe,
    pub window: BacktestWindow,
    /// Starting cash; the default engine requires a finite, positive value.
    pub initial_capital: f64,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SnapshotInterval {
    /// Last available in-window bar of each UTC day.
    #[default]
    Daily,
    /// Once per settled fill, not for the temporary order reservation.
    EveryTransaction,
    /// Once per in-window bar, including bars without fills.
    StrategyIteration,
}

/// Supplies historical market data for a backtest.
pub trait DataProvider {
    /// Open-stamped candles aligned with the close-stamped execution bars.
    fn execution_candles(&self) -> Option<&[super::market_data::OhlcvBar]> {
        None
    }
    /// Returns a borrowed slice of bars for `universe` through the inclusive
    /// end of `range`, with strictly increasing timestamps. Bars before
    /// `range.start()` may be included as warm-up history.
    ///
    /// # Errors
    /// Implementations may reject unsupported universes or invalid data.
    fn bars(&self, universe: &Universe, range: BacktestDateRange) -> Result<&[Bar]>;
}

impl<P: DataProvider + ?Sized> DataProvider for &P {
    fn execution_candles(&self) -> Option<&[super::market_data::OhlcvBar]> {
        P::execution_candles(*self)
    }
    fn bars(&self, universe: &Universe, range: BacktestDateRange) -> Result<&[Bar]> {
        P::bars(*self, universe, range)
    }
}

/// A strategy and its execution clock in a shared portfolio.
pub struct ExecutionInput<'a> {
    pub strategy: &'a dyn Strategy,
    pub universe: &'a Universe,
    pub bars: &'a [Bar],
    pub candles: Option<&'a [super::market_data::OhlcvBar]>,
}

/// Executes a strategy against supplied historical data.
pub trait BacktestEngine {
    fn run_combined(
        &self,
        _config: RunConfiguration<'_>,
        _inputs: &[ExecutionInput<'_>],
    ) -> Result<BacktestResult> {
        Err(BacktestError::InvalidInput(
            "combined strategies require an event engine",
        ))
    }
    /// Runs `strategy` with the configuration in `study` on time-ordered
    /// `bars`, which may include warm-up history before the trading window.
    /// Returns the simulated fills, equity curve, and strategy diagnostics.
    ///
    /// # Errors
    /// Returns an error if execution cannot proceed, for example because of
    /// invalid inputs or a strategy failure.
    fn run(&self, study: &Study, strategy: &dyn Strategy, bars: &[Bar]) -> Result<BacktestResult>;

    fn run_configured(
        &self,
        config: RunConfiguration<'_>,
        strategy: &dyn Strategy,
        bars: &[Bar],
    ) -> Result<BacktestResult> {
        if *config.settings != BacktestRunConfiguration::default() {
            return Err(BacktestError::InvalidInput(
                "engine does not support custom run settings",
            ));
        }
        self.run(config.study, strategy, bars)
    }
}

/// An executed trade, distinct from an intent that may not be filled.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct Fill {
    pub position_id: u64,
    pub symbol: String,
    pub strategy_id: String,
    /// Fee and total adverse price movement in quote currency.
    pub fee: f64,
    pub slippage: f64,
    /// Execution timestamp in Unix seconds (UTC).
    pub timestamp: i64,
    pub signal: Signal,
    pub price: f64,
    /// Number of units traded; direction is encoded in `signal`.
    pub quantity: f64,
    /// Identifier of the strategy, score card, or risk rule that emitted the action.
    pub source: String,
    /// Optional explanation attached to the executed intent.
    pub decision_trace: Option<DecisionTrace>,
}

/// Stores fills for one simulation run in execution order.
///
/// The vector engine uses this as a run-local buffer, not as a durable
/// transaction boundary for order, position, or cash updates.
pub trait TradeRepository {
    /// Appends `fill`, or returns a storage error.
    fn record(&mut self, fill: Fill) -> Result<()>;

    /// Consumes the repository and returns all recorded fills in execution order.
    ///
    /// Returns a storage error if the fills cannot be read.
    fn into_fills(self: Box<Self>) -> Result<Vec<Fill>>;
}

/// Account value at a particular point in the trading window.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct EquityPoint {
    /// Timestamp in Unix seconds (UTC).
    pub timestamp: i64,
    /// Cash plus the marked value of open positions, accounting for shorts.
    pub value: f64,
}

/// Output from a single backtest run.
#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub struct BacktestResult {
    pub trading_symbol: String,
    /// Distinguishes a validation run from a vector sweep in a study bundle.
    pub event_driven: bool,
    pub metadata: serde_json::Map<String, serde_json::Value>,
    /// External funding applied to this run, separate from trading profits.
    pub deposits: Vec<(i64, f64)>,
    pub signal_events: Vec<SignalEvent>,
    /// Per-decision state, retained only when requested for an event run.
    pub run_reports: Vec<RunReport>,
    /// Storage identifier for explicit retrieval of persisted reports.
    pub run_id: Option<String>,
    pub study_name: String,
    pub strategy_name: String,
    pub fills: Vec<Fill>,
    pub portfolio_snapshots: Vec<PortfolioSnapshot>,
    pub position_snapshots: Vec<PositionSnapshot>,
    pub equity: Vec<EquityPoint>,
    /// Last marked account value, including positions still open at the end.
    pub final_equity: f64,
    /// Strategy diagnostics, which can include decisions that did not produce fills.
    pub decision_traces: Vec<DecisionTrace>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct SignalEvent {
    pub timestamp: i64,
    pub symbol: String,
    pub signal: Signal,
    pub source: String,
    pub reason: String,
    pub fill_index: Option<usize>,
}

impl BacktestResult {
    /// Executed signals have a fill index; rejected signals record the reason instead.
    pub fn events<'a>(
        &'a self,
        symbol: Option<&'a str>,
        reason: Option<&'a str>,
    ) -> impl Iterator<Item = &'a SignalEvent> {
        self.signal_events.iter().filter(move |event| {
            symbol.is_none_or(|s| s == event.symbol) && reason.is_none_or(|r| r == event.reason)
        })
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RunReport {
    pub timestamp: i64,
    pub cash: f64,
    pub position: f64,
    pub equity: f64,
    pub decision: Signal,
    pub fill_index: Option<usize>,
}
