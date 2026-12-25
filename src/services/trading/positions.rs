use crate::domain::Result;
use crate::domain::models::{OrderSide, Position};
use crate::domain::repositories::PositionRepository;
use crate::infrastructure::repositories::trading::TradingRepository;

use super::{finite, subtract};

/// Reads asset holdings and applies the position side of settlement.
pub struct PositionService<'a>(&'a TradingRepository);

impl<'a> PositionService<'a> {
    pub(crate) fn new(repository: &'a TradingRepository) -> Self {
        Self(repository)
    }

    /// Returns the position for `symbol`, or `None` before its first accepted order.
    /// The portfolio's quote position reports unallocated cash, excluding reserves.
    pub fn get(&self, symbol: &str) -> Option<&'a Position> {
        self.0.position(symbol)
    }

    /// Returns all known asset positions, including flat positions.
    pub fn all(&self) -> impl Iterator<Item = &'a Position> {
        self.0.positions()
    }

    pub(super) fn current(&self, symbol: &str) -> Position {
        self.get(symbol).cloned().unwrap_or_else(|| Position {
            symbol: symbol.into(),
            amount: 0.0,
            cost: 0.0,
            reserved_quantity: 0.0,
        })
    }

    pub(super) fn settle(
        position: &mut Position,
        side: OrderSide,
        quantity: f64,
        basis: f64,
    ) -> Result<()> {
        position.amount = match side {
            OrderSide::Buy => position.amount + quantity,
            OrderSide::Short => position.amount - quantity,
            OrderSide::Sell => subtract(position.amount, quantity),
            OrderSide::Cover => -subtract(-position.amount, quantity),
        };
        if side.is_entry() {
            position.cost += basis;
        } else {
            position.cost = if position.amount == 0.0 {
                0.0
            } else {
                subtract(position.cost, basis)
            };
            position.reserved_quantity = subtract(position.reserved_quantity, quantity);
        }
        finite(&[position.amount, position.cost, position.reserved_quantity])
    }
}
