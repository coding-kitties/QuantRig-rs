use std::collections::BTreeSet;

use super::{Store, check_id};
use crate::domain::Result;
use crate::domain::models::{
    Order, Portfolio, PortfolioSnapshot, Position, PositionSnapshot, Trade,
};
use crate::domain::repositories::{
    OrderKind, OrderQuery, PortfolioQuery, PortfolioSnapshotQuery, PositionQuery,
    PositionSnapshotQuery, TradeQuery,
};

pub(crate) trait Filter<T>: Default + PartialEq {
    const SORT: bool = false;
    fn predicate(&self, db: &impl Store) -> Result<impl Fn(&T) -> bool>;
    fn sort(&self, _records: &mut [T]) {}
}

fn text(filter: &Option<String>, actual: &str) -> bool {
    filter
        .as_ref()
        .is_none_or(|expected| expected.eq_ignore_ascii_case(actual))
}

impl Filter<Order> for OrderQuery {
    const SORT: bool = true;

    fn predicate(&self, _: &impl Store) -> Result<impl Fn(&Order) -> bool> {
        if let Some(id) = self.id {
            check_id(id)?;
        }
        Ok(|order: &Order| {
            self.id.is_none_or(|id| order.id == id)
                && self
                    .external_id
                    .as_ref()
                    .is_none_or(|id| order.details.external_id.as_ref() == Some(id))
                && self.portfolio_id.is_none_or(|id| order.portfolio_id == id)
                && self
                    .position
                    .as_ref()
                    .is_none_or(|ids| ids.contains(&order.position_id))
                && self
                    .order_side
                    .is_none_or(|side| order.request.side == side)
                && self
                    .order_type
                    .is_none_or(|kind| OrderKind::from(order.request.order_type) == kind)
                && self.status.is_none_or(|status| order.status == status)
                && self.price.is_none_or(|price| order.price() == Some(price))
                && self
                    .amount
                    .is_none_or(|amount| order.request.quantity == amount)
                && text(&self.target_symbol, &order.request.symbol)
                && text(&self.trading_symbol, &order.trading_symbol)
        })
    }

    fn sort(&self, records: &mut [Order]) {
        records.sort_unstable_by(|a, b| {
            let time = a.request.created_at.cmp(&b.request.created_at);
            let time = if self.order_by_created_at_asc {
                time
            } else {
                time.reverse()
            };
            time.then_with(|| a.request.symbol.cmp(&b.request.symbol))
                .then_with(|| a.trading_symbol.cmp(&b.trading_symbol))
                .then_with(|| a.strategy_id().cmp(&b.strategy_id()))
                .then_with(|| a.request.side.to_string().cmp(&b.request.side.to_string()))
                .then_with(|| {
                    a.request
                        .order_type
                        .to_string()
                        .cmp(&b.request.order_type.to_string())
                })
                .then_with(|| {
                    a.price()
                        .partial_cmp(&b.price())
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| a.request.quantity.total_cmp(&b.request.quantity))
                .then_with(|| a.id.cmp(&b.id))
        });
    }
}

impl Filter<Position> for PositionQuery {
    fn predicate(&self, db: &impl Store) -> Result<impl Fn(&Position) -> bool> {
        if let Some(id) = self.id {
            check_id(id)?;
        }
        let linked = self
            .order_id
            .map(|id| db.lookup::<Order>(id))
            .transpose()?
            .flatten();
        Ok(move |p: &Position| {
            self.id.is_none_or(|id| p.id == id)
                && (self.order_id.is_none()
                    || linked
                        .as_ref()
                        .is_some_and(|order| order.position_id == p.id))
                && text(&self.symbol, &p.symbol)
                && self.portfolio.is_none_or(|id| p.portfolio_id == id)
                && self.amount.is_none_or(|n| p.amount == n)
                && self.amount_gt.is_none_or(|n| p.amount > n)
                && self.amount_gte.is_none_or(|n| p.amount >= n)
                && self.amount_lt.is_none_or(|n| p.amount < n)
                && self.amount_lte.is_none_or(|n| p.amount <= n)
        })
    }
}

impl Filter<Portfolio> for PortfolioQuery {
    fn predicate(&self, db: &impl Store) -> Result<impl Fn(&Portfolio) -> bool> {
        if let Some(id) = self.id {
            check_id(id)?;
        }
        let linked = self
            .position
            .map(|id| db.lookup::<Position>(id))
            .transpose()?
            .flatten();
        Ok(move |p: &Portfolio| {
            self.id.is_none_or(|id| p.id == id)
                && (self.position.is_none()
                    || linked
                        .as_ref()
                        .is_some_and(|position| position.portfolio_id == p.id))
                && text(&self.identifier, &p.identifier)
                && text(&self.market, &p.market)
        })
    }
}

impl Filter<Trade> for TradeQuery {
    fn predicate(&self, db: &impl Store) -> Result<impl Fn(&Trade) -> bool> {
        let mut position_ids = BTreeSet::new();
        if let Some(portfolio_id) = self.portfolio_id {
            db.scan(|position: &Position| {
                if position.portfolio_id == portfolio_id {
                    position_ids.insert(position.id);
                }
                true
            })?;
        }
        Ok(move |trade: &Trade| {
            (self.portfolio_id.is_none()
                || trade
                    .orders
                    .iter()
                    .any(|order| position_ids.contains(&order.position_id)))
                && self
                    .order_id
                    .is_none_or(|id| trade.orders.iter().any(|order| order.id == id))
                && self.status.is_none_or(|status| trade.status() == status)
                && text(&self.target_symbol, &trade.symbol)
                && text(&self.trading_symbol, &trade.trading_symbol)
                && self
                    .opened_at_gte
                    .is_none_or(|time| trade.opened_at >= time)
        })
    }
}

impl Filter<PortfolioSnapshot> for PortfolioSnapshotQuery {
    fn predicate(&self, _: &impl Store) -> Result<impl Fn(&PortfolioSnapshot) -> bool> {
        Ok(|s: &PortfolioSnapshot| {
            self.portfolio_id.is_none_or(|id| s.portfolio_id == id)
                && self.created_at.is_none_or(|t| s.created_at == t)
                && self.created_at_gt.is_none_or(|t| s.created_at > t)
                && self.created_at_gte.is_none_or(|t| s.created_at >= t)
                && self.created_at_lt.is_none_or(|t| s.created_at < t)
                && self.created_at_lte.is_none_or(|t| s.created_at <= t)
        })
    }
}

impl Filter<PositionSnapshot> for PositionSnapshotQuery {
    fn predicate(&self, _: &impl Store) -> Result<impl Fn(&PositionSnapshot) -> bool> {
        Ok(|s: &PositionSnapshot| {
            self.portfolio_id.is_none_or(|id| s.portfolio_id == id)
                && self
                    .portfolio_snapshot
                    .is_none_or(|id| s.portfolio_snapshot_id == id)
        })
    }
}
