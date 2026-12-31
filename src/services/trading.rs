//! Portfolio-scoped services sharing a transactional repository provider.

mod orders;
mod portfolios;
mod positions;
mod snapshots;
mod trades;

pub use orders::OrderService;
pub use portfolios::{OrderCostOverview, PortfolioService};
pub use positions::PositionService;
pub use snapshots::{PortfolioSnapshotService, PositionSnapshotService};
pub use trades::TradeService;

use crate::domain::backtesting::{Fill, TradeRepository};
use crate::domain::{BacktestError, Result};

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

pub(crate) fn near(left: f64, right: f64) -> bool {
    left.is_finite()
        && right.is_finite()
        && (left - right).abs() <= 8.0 * f64::EPSILON * left.abs().max(right.abs())
}

pub(crate) fn subtract(total: f64, used: f64) -> f64 {
    if near(total, used) { 0.0 } else { total - used }
}

fn finite(values: &[f64]) -> Result<()> {
    if values.iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(BacktestError::InvalidAccountValue)
    }
}
