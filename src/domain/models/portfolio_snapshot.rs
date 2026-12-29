use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Portfolio, Position, PositionSnapshot};
use crate::domain::{BacktestError, Result};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PortfolioSnapshot {
    pub id: u64,
    pub portfolio_id: u64,
    pub trading_symbol: String,
    pub pending_value: f64,
    pub unallocated: f64,
    pub net_size: f64,
    pub total_net_gain: f64,
    pub total_revenue: f64,
    pub total_cost: f64,
    pub total_value: f64,
    pub cash_flow: f64,
    pub created_at: i64,
    pub position_snapshots: Vec<PositionSnapshot>,
    pub metadata: Map<String, Value>,
}

impl PortfolioSnapshot {
    pub(crate) fn link_positions(&mut self) {
        for holding in &mut self.position_snapshots {
            holding.portfolio_snapshot_id = self.id;
        }
    }

    pub fn capture<'a>(
        id: u64,
        created_at: i64,
        portfolio: &Portfolio,
        positions: impl IntoIterator<Item = &'a Position>,
        pending_value: f64,
        total_value: f64,
    ) -> Result<Self> {
        if !pending_value.is_finite() || !total_value.is_finite() {
            return Err(BacktestError::InvalidAccountValue);
        }
        let position_snapshots = positions
            .into_iter()
            .map(|position| PositionSnapshot {
                id: 0,
                portfolio_snapshot_id: id,
                created_at,
                position: position.clone(),
            })
            .collect();
        Ok(Self {
            id,
            portfolio_id: portfolio.id,
            trading_symbol: portfolio.trading_symbol.clone(),
            pending_value,
            unallocated: portfolio.unallocated(),
            net_size: portfolio.net_size(),
            total_net_gain: portfolio.total_net_gain(),
            total_revenue: portfolio.total_revenue,
            total_cost: portfolio.total_cost,
            total_value,
            cash_flow: 0.0,
            created_at,
            position_snapshots,
            metadata: Map::new(),
        })
    }

    pub fn long_exposure(&self) -> f64 {
        self.position_snapshots.iter().map(|p| p.long_cost).sum()
    }
    pub fn short_exposure(&self) -> f64 {
        self.position_snapshots.iter().map(|p| p.short_cost).sum()
    }
    pub fn net_exposure(&self) -> f64 {
        self.long_exposure() - self.short_exposure()
    }
    pub fn gross_exposure(&self) -> f64 {
        self.long_exposure() + self.short_exposure()
    }
}
