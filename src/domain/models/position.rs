use serde::{Deserialize, Serialize};

use crate::domain::{BacktestError, Result};

/// Signed net holding and the long and short legs underlying it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "PositionRecord")]
pub struct Position {
    pub id: u64,
    pub portfolio_id: u64,
    pub symbol: String,
    pub amount: f64,
    pub cost: f64,
    pub long_amount: f64,
    pub short_amount: f64,
    pub long_cost: f64,
    pub short_cost: f64,
    pub reserved_quantity: f64,
}

#[derive(Deserialize)]
struct PositionRecord {
    id: u64,
    portfolio_id: u64,
    symbol: String,
    long_amount: f64,
    short_amount: f64,
    long_cost: f64,
    short_cost: f64,
    reserved_quantity: f64,
}

impl TryFrom<PositionRecord> for Position {
    type Error = BacktestError;

    fn try_from(row: PositionRecord) -> Result<Self> {
        let mut position = Self::hedged(
            row.symbol,
            row.long_amount,
            row.short_amount,
            row.long_cost,
            row.short_cost,
        )?;
        position.id = row.id;
        position.portfolio_id = row.portfolio_id;
        position.reserved_quantity = row.reserved_quantity;
        Ok(position)
    }
}

impl Position {
    pub fn new(symbol: impl Into<String>, amount: f64, cost: f64) -> Result<Self> {
        if !amount.is_finite() {
            return Err(BacktestError::InvalidAccountValue);
        }
        if amount < 0.0 {
            Self::hedged(symbol, 0.0, -amount, 0.0, cost)
        } else {
            Self::hedged(symbol, amount, 0.0, cost, 0.0)
        }
    }

    pub fn hedged(
        symbol: impl Into<String>,
        long_amount: f64,
        short_amount: f64,
        long_cost: f64,
        short_cost: f64,
    ) -> Result<Self> {
        let symbol = symbol.into().to_ascii_uppercase();
        if symbol.trim().is_empty()
            || [long_amount, short_amount, long_cost, short_cost]
                .iter()
                .any(|x| !x.is_finite() || *x < 0.0)
        {
            return Err(BacktestError::InvalidInput(
                "position requires a symbol and finite nonnegative legs",
            ));
        }
        if !(long_amount + short_amount).is_finite() || !(long_cost + short_cost).is_finite() {
            return Err(BacktestError::InvalidAccountValue);
        }
        let amount = long_amount - short_amount;
        let cost = if amount > 0.0 {
            long_cost
        } else if amount < 0.0 {
            short_cost
        } else if long_amount == 0.0 {
            long_cost + short_cost
        } else {
            0.0
        };
        Ok(Self {
            id: 0,
            portfolio_id: 0,
            symbol,
            amount,
            cost,
            long_amount,
            short_amount,
            long_cost,
            short_cost,
            reserved_quantity: 0.0,
        })
    }

    pub fn set_net(&mut self, amount: f64, cost: f64) -> Result<()> {
        *self = Self {
            id: self.id,
            portfolio_id: self.portfolio_id,
            reserved_quantity: self.reserved_quantity,
            ..Self::new(&self.symbol, amount, cost)?
        };
        Ok(())
    }

    pub fn gross_amount(&self) -> f64 {
        self.long_amount + self.short_amount
    }
    pub fn net_cost(&self) -> f64 {
        self.long_cost - self.short_cost
    }
    pub fn gross_cost(&self) -> f64 {
        self.long_cost + self.short_cost
    }

    pub fn available_quantity(&self) -> f64 {
        (self.amount.abs() - self.reserved_quantity).max(0.0)
    }
}
