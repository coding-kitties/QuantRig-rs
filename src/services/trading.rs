//! Run-local order, trade, and position services for simulated execution.

mod orders;
mod positions;
mod trades;

pub use orders::OrderService;
pub use positions::PositionService;
pub use trades::TradeService;

use std::path::Path;

use crate::domain::backtesting::{Fill, TradeRepository};
use crate::domain::models::Portfolio;
use crate::domain::repositories::{
    OrderRepository, PortfolioRepository, PositionRepository, TradeLotRepository,
};
use crate::domain::{BacktestError, Result};
use crate::infrastructure::repositories::trading::TradingRepository;

/// A single simulation portfolio and its run-local accounting services.
pub struct TradingSession {
    repository: TradingRepository,
}

impl TradingSession {
    /// Creates an empty session funded with `initial_cash` in `trading_symbol`.
    ///
    /// Returns an error if the symbol is blank or cash is not finite and positive.
    pub fn new(trading_symbol: impl Into<String>, initial_cash: f64) -> Result<Self> {
        Ok(Self {
            repository: TradingRepository::new(Self::initial_portfolio(
                trading_symbol,
                initial_cash,
            )?),
        })
    }

    /// Creates or reopens a single trading session in the SQLite file at `path`.
    ///
    /// The quote symbol and initial cash must match when reopening. Storage errors
    /// leave the current order transition unapplied.
    pub fn open_sqlite(
        path: impl AsRef<Path>,
        trading_symbol: impl Into<String>,
        initial_cash: f64,
    ) -> Result<Self> {
        Ok(Self {
            repository: TradingRepository::open(
                path.as_ref(),
                Self::initial_portfolio(trading_symbol, initial_cash)?,
            )?,
        })
    }

    fn initial_portfolio(
        trading_symbol: impl Into<String>,
        initial_cash: f64,
    ) -> Result<Portfolio> {
        let trading_symbol = trading_symbol.into();
        if trading_symbol.trim().is_empty() || !positive(initial_cash) {
            return Err(BacktestError::InvalidInput(
                "portfolio requires a quote symbol and finite positive initial cash",
            ));
        }
        Ok(Portfolio {
            trading_symbol,
            initial_cash,
            available_cash: initial_cash,
            reserved_cash: 0.0,
            realized_pnl: 0.0,
            fees: 0.0,
        })
    }

    /// Returns current portfolio cash, fees, and realized P&L.
    pub fn portfolio(&self) -> &Portfolio {
        self.repository.portfolio()
    }

    /// Returns read-only access to the session's repositories.
    ///
    /// Mutations go through the order service so related records change together.
    pub fn repositories(
        &self,
    ) -> &(impl OrderRepository + PortfolioRepository + PositionRepository + TradeLotRepository)
    {
        &self.repository
    }

    /// Returns the service that controls order and settlement transitions.
    pub fn orders(&mut self) -> OrderService<'_> {
        OrderService::new(&mut self.repository)
    }

    /// Returns a read-only position service over the current ledger.
    pub fn positions(&self) -> PositionService<'_> {
        PositionService::new(&self.repository)
    }

    /// Returns a read-only trade service over the current ledger.
    pub fn trades(&self) -> TradeService<'_> {
        TradeService::new(&self.repository)
    }
}

/// Records the engine's strategy-facing execution report.
pub(crate) struct FillRecorder {
    repository: Box<dyn TradeRepository>,
}

impl FillRecorder {
    pub(crate) fn new(repository: Box<dyn TradeRepository>) -> Self {
        Self { repository }
    }

    pub(crate) fn record_fill(&mut self, fill: Fill) -> Result<()> {
        self.repository.record(fill)
    }

    pub(crate) fn into_fills(self) -> Result<Vec<Fill>> {
        self.repository.into_fills()
    }
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn near(left: f64, right: f64) -> bool {
    left.is_finite()
        && right.is_finite()
        && (left - right).abs() <= 8.0 * f64::EPSILON * left.abs().max(right.abs())
}

fn subtract(total: f64, used: f64) -> f64 {
    if near(total, used) { 0.0 } else { total - used }
}

fn finite(values: &[f64]) -> Result<()> {
    if values.iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(BacktestError::InvalidAccountValue)
    }
}
