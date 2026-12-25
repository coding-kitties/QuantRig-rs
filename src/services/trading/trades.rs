use crate::domain::models::{Execution, Order, OrderId, Trade, TradeSide};
use crate::domain::repositories::TradeLotRepository;
use crate::domain::{BacktestError, Result};
use crate::infrastructure::repositories::trading::TradingRepository;

use super::{finite, near, subtract};

/// Reads trade lots and plans FIFO reservations and settlement.
pub struct TradeService<'a>(&'a TradingRepository);

pub(super) struct Settlement {
    pub(super) lots: Vec<Trade>,
    pub(super) cost_basis: f64,
    pub(super) realized_pnl: f64,
}

impl<'a> TradeService<'a> {
    pub(crate) fn new(repository: &'a TradingRepository) -> Self {
        Self(repository)
    }

    /// Returns the trade opened by `order_id`, if that order has filled.
    pub fn get(&self, order_id: OrderId) -> Option<&'a Trade> {
        self.0.trade(order_id)
    }

    /// Returns all opened lots, including closed ones, by opening order ID.
    pub fn all(&self) -> impl Iterator<Item = &'a Trade> {
        self.0.trades()
    }

    pub(super) fn reserve(&self, order: &mut Order) -> Result<Vec<Trade>> {
        let mut lots = Vec::new();
        let mut remaining = order.request.quantity;
        for trade in self.0.open_lots(&order.request.symbol) {
            if trade.side != order.request.side.trade_side() || trade.available_quantity() == 0.0 {
                continue;
            }
            let mut trade = trade.clone();
            let reserved = if near(remaining, trade.available_quantity()) {
                remaining
            } else {
                remaining.min(trade.available_quantity())
            };
            trade.reserved_quantity += reserved;
            remaining = subtract(remaining, reserved);
            order.allocations.push((trade.opening_order_id, reserved));
            lots.push(trade);
            if remaining == 0.0 {
                return Ok(lots);
            }
        }
        Err(BacktestError::InvalidInput(
            "exit exceeds unreserved position quantity",
        ))
    }

    pub(super) fn release(&self, order: &mut Order) -> Vec<Trade> {
        order
            .allocations
            .drain(..)
            .filter(|(_, units)| *units > 0.0)
            .map(|(id, units)| {
                let mut lot = self.0.trade(id).expect("allocated lot is indexed").clone();
                lot.reserved_quantity = subtract(lot.reserved_quantity, units);
                lot
            })
            .collect()
    }

    pub(super) fn settle(
        &self,
        order: &mut Order,
        execution: Execution,
        notional: f64,
    ) -> Result<Settlement> {
        if order.request.side.is_entry() {
            let mut lot = self.get(order.id).cloned().unwrap_or_else(|| Trade {
                opening_order_id: order.id,
                symbol: order.request.symbol.clone(),
                side: order.request.side.trade_side(),
                opened_at: execution.timestamp,
                closed_at: None,
                opened_quantity: 0.0,
                remaining_quantity: 0.0,
                remaining_cost: 0.0,
                realized_pnl: 0.0,
                reserved_quantity: 0.0,
                remaining_entry_fees: 0.0,
            });
            lot.opened_quantity += execution.quantity;
            lot.remaining_quantity += execution.quantity;
            lot.remaining_cost += notional;
            lot.remaining_entry_fees += execution.fee;
            lot.closed_at = None;
            finite(&[
                lot.opened_quantity,
                lot.remaining_quantity,
                lot.remaining_cost,
                lot.remaining_entry_fees,
            ])?;
            return Ok(Settlement {
                lots: vec![lot],
                cost_basis: notional,
                realized_pnl: 0.0,
            });
        }

        let mut settlement = Settlement {
            lots: Vec::new(),
            cost_basis: 0.0,
            realized_pnl: 0.0,
        };
        let mut remaining = execution.quantity;
        for (id, reserved) in &mut order.allocations {
            if *reserved == 0.0 {
                continue;
            }
            let mut lot = self.0.trade(*id).expect("allocated lot is indexed").clone();
            let quantity = if near(remaining, *reserved) {
                remaining
            } else {
                remaining.min(*reserved)
            };
            let share = if near(quantity, lot.remaining_quantity) {
                1.0
            } else {
                quantity / lot.remaining_quantity
            };
            let cost = lot.remaining_cost * share;
            let entry_fee = lot.remaining_entry_fees * share;
            let exit_fee = execution.fee * (quantity / execution.quantity);
            let value = quantity * execution.price;
            let pnl = match lot.side {
                TradeSide::Long => value - cost,
                TradeSide::Short => cost - value,
            } - entry_fee
                - exit_fee;
            lot.remaining_quantity = subtract(lot.remaining_quantity, quantity);
            lot.remaining_cost = subtract(lot.remaining_cost, cost);
            lot.remaining_entry_fees = subtract(lot.remaining_entry_fees, entry_fee);
            lot.reserved_quantity = subtract(lot.reserved_quantity, quantity);
            lot.realized_pnl += pnl;
            if lot.remaining_quantity == 0.0 {
                lot.closed_at = Some(execution.timestamp);
            }
            *reserved = subtract(*reserved, quantity);
            remaining = subtract(remaining, quantity);
            settlement.cost_basis += cost;
            settlement.realized_pnl += pnl;
            finite(&[
                lot.realized_pnl,
                settlement.cost_basis,
                settlement.realized_pnl,
            ])?;
            settlement.lots.push(lot);
            if remaining == 0.0 {
                return Ok(settlement);
            }
        }
        Err(BacktestError::InvalidInput(
            "fill exceeds reserved exit quantity",
        ))
    }
}
