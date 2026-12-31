use crate::domain::models::{
    Execution, Order, OrderId, RiskRule, Trade, TradeSide, TradeStatus, TradeStopLoss,
    TradeTakeProfit,
};
use crate::domain::repositories::{RepositoryProvider, TradeQuery};
use crate::domain::{BacktestError, Result};

use super::{finite, near, subtract};

/// Reads trade lots and plans FIFO reservations and settlement.
pub struct TradeService<'a> {
    repositories: &'a dyn RepositoryProvider,
    portfolio_id: u64,
}

pub(super) struct Settlement {
    pub(super) lots: Vec<Trade>,
    pub(super) cost_basis: f64,
    pub(super) realized_pnl: f64,
}

impl<'a> TradeService<'a> {
    pub(crate) fn new(repositories: &'a dyn RepositoryProvider, portfolio_id: u64) -> Self {
        Self {
            repositories,
            portfolio_id,
        }
    }

    /// Returns the trade opened by `order_id`, if that order has filled.
    pub fn get(&self, order_id: OrderId) -> Result<Option<Trade>> {
        Ok(self
            .get_all(TradeQuery {
                order_id: Some(order_id),
                ..Default::default()
            })?
            .into_iter()
            .find(|trade| trade.opening_order_id == order_id))
    }

    /// Include closed lots when no status filter is supplied.
    pub fn all(&self) -> Result<Vec<Trade>> {
        self.get_all(TradeQuery::default())
    }

    pub fn get_all(&self, mut query: TradeQuery) -> Result<Vec<Trade>> {
        query.portfolio_id = Some(self.portfolio_id);
        self.repositories.trades().get_all(&query)
    }

    fn require(&self, order_id: OrderId) -> Result<Trade> {
        self.get(order_id)?
            .ok_or(BacktestError::InvalidInput("trade not found in portfolio"))
    }

    fn open_lots(&self, symbol: &str) -> Result<Vec<Trade>> {
        let mut trades = self.get_all(TradeQuery {
            target_symbol: Some(symbol.into()),
            status: Some(TradeStatus::Open),
            ..Default::default()
        })?;
        trades.sort_by_key(|trade| (trade.opened_at, trade.opening_order_id));
        Ok(trades)
    }

    /// Persist marks and update trailing levels for all open lots of this asset.
    pub fn update_trades_with_market_data(
        &self,
        symbol: &str,
        price: f64,
        timestamp: i64,
    ) -> Result<()> {
        if !super::positive(price) {
            return Err(BacktestError::InvalidInput("invalid trade mark"));
        }
        let tx = self.repositories.begin()?;
        for mut trade in self.open_lots(symbol)? {
            if trade.updated_at.is_some_and(|last| timestamp < last) {
                return Err(BacktestError::InvalidInput(
                    "trade mark predates last update",
                ));
            }
            trade.update_price(price, timestamp);
            self.repositories.trades().update(trade.id, trade)?;
        }
        tx.commit()
    }

    /// Report open lots with a triggered stop or target at the last recorded mark.
    /// This does not place orders or consume the remaining exit quantity.
    pub fn triggered_trades(&self, symbol: &str) -> Result<Vec<Trade>> {
        let mut lots = self.open_lots(symbol)?;
        lots.retain_mut(|trade| {
            trade.available_quantity() > 0.0
                && trade.last_reported_price.is_some_and(|price| {
                    trade
                        .stop_losses
                        .iter_mut()
                        .any(|stop| stop.has_triggered(price))
                        || trade
                            .take_profits
                            .iter_mut()
                            .any(|target| target.has_triggered(price))
                })
        });
        Ok(lots)
    }

    /// Add a protective stop to an existing open trade.
    pub fn add_stop_loss(&self, order_id: OrderId, rule: RiskRule) -> Result<Trade> {
        self.add_rule(order_id, rule, |trade| {
            trade.stop_losses.push(TradeStopLoss::new(trade, rule))
        })
    }

    /// Add a profit target to an existing open trade.
    pub fn add_take_profit(&self, order_id: OrderId, rule: RiskRule) -> Result<Trade> {
        self.add_rule(order_id, rule, |trade| {
            trade.take_profits.push(TradeTakeProfit::new(trade, rule))
        })
    }

    fn add_rule(
        &self,
        order_id: OrderId,
        rule: RiskRule,
        apply: impl FnOnce(&mut Trade),
    ) -> Result<Trade> {
        let tx = self.repositories.begin()?;
        let mut trade = self.require(order_id)?;
        if trade.status() != TradeStatus::Open
            || !super::positive(rule.percentage)
            || !super::positive(rule.sell_percentage)
            || rule.sell_percentage > 100.0
        {
            return Err(BacktestError::InvalidInput("invalid rule or closed trade"));
        }
        apply(&mut trade);
        let trade = self.repositories.trades().update(trade.id, trade)?;
        tx.commit()?;
        Ok(trade)
    }

    pub(super) fn save(&self, trade: Trade) -> Result<()> {
        if trade.id == 0 {
            self.repositories.trades().create(trade)?;
        } else {
            self.repositories.trades().update(trade.id, trade)?;
        }
        Ok(())
    }

    pub(super) fn reserve(&self, order: &mut Order) -> Result<Vec<Trade>> {
        let mut lots = Vec::new();
        let mut remaining = order.request.quantity;
        for mut trade in self.open_lots(&order.request.symbol)? {
            if trade.side != order.request.side.trade_side() || trade.available_quantity() == 0.0 {
                continue;
            }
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

    pub(super) fn release(&self, order: &mut Order) -> Result<Vec<Trade>> {
        order
            .allocations
            .drain(..)
            .filter(|(_, units)| *units > 0.0)
            .map(|(id, units)| {
                let mut lot = self.require(id)?;
                lot.reserved_quantity = subtract(lot.reserved_quantity, units);
                Ok(lot)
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
            let mut lot = self
                .get(order.id)?
                .unwrap_or_else(|| Trade::from_order(order, execution.timestamp));
            lot.opened_quantity += execution.quantity;
            lot.cost = order.filled_value + notional;
            lot.open_price = lot.cost / lot.opened_quantity;
            lot.total_fees += execution.fee;
            lot.remaining_quantity += execution.quantity;
            lot.remaining_cost += notional;
            lot.remaining_entry_fees += execution.fee;
            if lot.closed_at.take().is_some() {
                lot.stop_losses.clear();
                lot.take_profits.clear();
            }
            lot.apply_entry_rules(order);
            lot.update_price(execution.price, execution.timestamp);
            finite(&[
                lot.open_price,
                lot.cost,
                lot.total_fees,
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
            let mut lot = self.require(*id)?;
            let quantity = if near(remaining, *reserved) {
                remaining
            } else {
                remaining.min(*reserved)
            };
            let (cost, pnl) = Self::settle_exit(&mut lot, execution, quantity);
            lot.reserved_quantity = subtract(lot.reserved_quantity, quantity);
            *reserved = subtract(*reserved, quantity);
            remaining = subtract(remaining, quantity);
            settlement.cost_basis += cost;
            settlement.realized_pnl += pnl;
            finite(&[
                lot.realized_pnl,
                lot.total_fees,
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

    /// Allocate the same share of entry cost and fees for live and replayed exits.
    pub(crate) fn settle_exit(lot: &mut Trade, execution: Execution, quantity: f64) -> (f64, f64) {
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
        lot.realized_pnl += pnl;
        lot.total_fees += exit_fee;
        lot.update_price(execution.price, execution.timestamp);
        if lot.remaining_quantity == 0.0 {
            lot.close(execution.timestamp);
        }
        (cost, pnl)
    }
}
