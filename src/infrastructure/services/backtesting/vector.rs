use super::InMemoryTradeRepository;
use super::simulation::{ExecutionTiming, run_simulation};
use crate::domain::Result;
use crate::domain::backtesting::{BacktestEngine, BacktestResult, Study};
use crate::domain::models::Bar;
use crate::services::trading::TradingSession;
use crate::strategies::Strategy;

/// A deterministic single-position engine. Fills occur at the signal bar's
/// close; open positions remain marked to market at the window's end.
///
/// Bars must be strictly ordered and end no later than the study window.
/// Prices must be finite and satisfy `0 < low <= close <= high`, including
/// on warm-up bars. No orders are filled before the start of the window.
pub struct VectorBacktestEngine;

impl BacktestEngine for VectorBacktestEngine {
    fn run(&self, study: &Study, strategy: &dyn Strategy, bars: &[Bar]) -> Result<BacktestResult> {
        run_simulation(
            ExecutionTiming::SignalClose,
            study,
            strategy,
            bars,
            |study| TradingSession::new(&study.universe.trading_symbol, study.initial_capital),
            || Box::<InMemoryTradeRepository>::default(),
        )
    }
}
