use serde::{Deserialize, Serialize};

use super::OrderSide;
use crate::domain::{BacktestError, Result};

/// Cash, settled earnings and cumulative activity for a single account.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Portfolio {
    pub id: u64,
    pub identifier: String,
    pub market: String,
    pub trading_symbol: String,
    #[serde(alias = "initial_balance")]
    pub initial_cash: f64,
    #[serde(alias = "unallocated")]
    pub available_cash: f64,
    pub reserved_cash: f64,
    #[serde(alias = "total_net_gain")]
    pub realized_pnl: f64,
    pub fees: f64,
    pub total_revenue: f64,
    pub total_cost: f64,
    pub total_trade_volume: f64,
    pub allocated: f64,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
    pub initialized: bool,
}

impl Portfolio {
    pub fn new(
        identifier: impl Into<String>,
        trading_symbol: impl Into<String>,
        initial_balance: f64,
        market: impl Into<String>,
    ) -> Result<Self> {
        let trading_symbol = trading_symbol.into().to_ascii_uppercase();
        if trading_symbol.trim().is_empty()
            || !initial_balance.is_finite()
            || initial_balance <= 0.0
        {
            return Err(BacktestError::InvalidInput(
                "portfolio requires a quote symbol and finite positive initial cash",
            ));
        }
        Ok(Self {
            id: 0,
            identifier: identifier.into(),
            market: market.into().to_ascii_uppercase(),
            trading_symbol,
            initial_cash: initial_balance,
            available_cash: initial_balance,
            reserved_cash: 0.0,
            realized_pnl: 0.0,
            fees: 0.0,
            total_revenue: 0.0,
            total_cost: 0.0,
            total_trade_volume: 0.0,
            allocated: 0.0,
            created_at: None,
            updated_at: None,
            initialized: false,
        })
    }

    pub fn cash(&self) -> f64 {
        self.available_cash + self.reserved_cash
    }
    pub fn unallocated(&self) -> f64 {
        self.available_cash
    }
    pub fn initial_balance(&self) -> f64 {
        self.initial_cash
    }
    pub fn net_size(&self) -> f64 {
        self.initial_cash + self.realized_pnl
    }
    pub fn realized(&self) -> f64 {
        self.realized_pnl
    }
    pub fn total_net_gain(&self) -> f64 {
        self.realized_pnl
    }

    pub(crate) fn record_fill(&mut self, side: OrderSide, notional: f64) -> Result<()> {
        self.total_trade_volume += notional;
        match side {
            OrderSide::Buy | OrderSide::Cover => self.total_cost += notional,
            OrderSide::Sell | OrderSide::Short => self.total_revenue += notional,
        }
        if !self.total_trade_volume.is_finite() || !self.net_size().is_finite() {
            return Err(BacktestError::InvalidAccountValue);
        }
        Ok(())
    }
}
