use crate::domain::Result;
use crate::domain::models::{OrderSide, Position};
use crate::domain::repositories::{PositionQuery, RepositoryProvider};

use super::{finite, subtract};

/// Reads asset holdings and applies the position side of settlement.
pub struct PositionService<'a> {
    repositories: &'a dyn RepositoryProvider,
    portfolio_id: u64,
}

impl<'a> PositionService<'a> {
    pub(crate) fn new(repositories: &'a dyn RepositoryProvider, portfolio_id: u64) -> Self {
        Self {
            repositories,
            portfolio_id,
        }
    }

    /// Returns the position for `symbol`, or `None` before its first accepted order.
    /// The portfolio's quote position reports unallocated cash, excluding reserves.
    pub fn get(&self, symbol: &str) -> Result<Option<Position>> {
        Ok(self
            .repositories
            .positions()
            .list(
                &PositionQuery {
                    portfolio: Some(self.portfolio_id),
                    symbol: Some(symbol.into()),
                    ..Default::default()
                },
                0,
                1,
            )?
            .pop())
    }

    /// Returns all known asset positions, including flat positions.
    pub fn all(&self) -> Result<Vec<Position>> {
        self.get_all(PositionQuery::default())
    }

    /// Restrict even explicit filters to the selected account.
    pub fn get_all(&self, mut query: PositionQuery) -> Result<Vec<Position>> {
        query.portfolio = Some(self.portfolio_id);
        self.repositories.positions().get_all(&query)
    }

    pub(super) fn current(&self, symbol: &str) -> Result<Position> {
        if let Some(position) = self.get(symbol)? {
            return Ok(position);
        }
        let mut position = Position::new(symbol, 0.0, 0.0)?;
        position.portfolio_id = self.portfolio_id;
        self.repositories.positions().create(position)
    }

    /// The quote holding excludes reserved funds and never carries an asset cost basis.
    pub(super) fn sync_quote(&self, symbol: &str, cash: f64) -> Result<()> {
        let mut quote = self
            .get(symbol)?
            .ok_or(crate::domain::BacktestError::InvalidInput(
                "missing quote position",
            ))?;
        quote.set_net(cash, 0.0)?;
        self.repositories.positions().update(quote.id, quote)?;
        Ok(())
    }

    pub(super) fn settle(
        position: &mut Position,
        side: OrderSide,
        quantity: f64,
        basis: f64,
    ) -> Result<()> {
        let amount = match side {
            OrderSide::Buy => position.amount + quantity,
            OrderSide::Short => position.amount - quantity,
            OrderSide::Sell => subtract(position.amount, quantity),
            OrderSide::Cover => -subtract(-position.amount, quantity),
        };
        let cost = if side.is_entry() {
            position.cost + basis
        } else {
            position.reserved_quantity = subtract(position.reserved_quantity, quantity);
            if amount == 0.0 {
                0.0
            } else {
                subtract(position.cost, basis)
            }
        };
        finite(&[amount, cost, position.reserved_quantity])?;
        position.set_net(amount, cost)
    }
}
