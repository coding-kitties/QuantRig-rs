use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::domain::Result;
use crate::domain::models::{Order, OrderId, Portfolio, Position, Trade, TradeStatus};
use crate::domain::repositories::{
    OrderRepository, PortfolioRepository, PositionRepository, TradeLotRepository,
};

mod sqlite;

use sqlite::SqliteStore;

/// Owns the four in-memory projections and optionally persists their changes together.
pub(crate) struct TradingRepository {
    portfolio: Portfolio,
    orders: BTreeMap<OrderId, Order>,
    pending_orders: BTreeSet<OrderId>,
    positions: BTreeMap<String, Position>,
    trades: BTreeMap<OrderId, Trade>,
    open_lots: BTreeMap<String, BTreeSet<(i64, OrderId)>>,
    sqlite: Option<SqliteStore>,
}

impl TradingRepository {
    pub(crate) fn new(portfolio: Portfolio) -> Self {
        let quote = Self::quote_position(&portfolio);
        Self {
            portfolio,
            orders: BTreeMap::new(),
            pending_orders: BTreeSet::new(),
            positions: BTreeMap::from([(quote.symbol.clone(), quote)]),
            trades: BTreeMap::new(),
            open_lots: BTreeMap::new(),
            sqlite: None,
        }
    }

    pub(crate) fn open(path: &Path, initial: Portfolio) -> Result<Self> {
        SqliteStore::open(path, initial)
    }

    fn quote_position(portfolio: &Portfolio) -> Position {
        Position {
            symbol: portfolio.trading_symbol.clone(),
            amount: portfolio.available_cash,
            cost: 0.0,
            reserved_quantity: 0.0,
        }
    }

    pub(crate) fn last_order_id(&self) -> Option<OrderId> {
        self.orders.last_key_value().map(|(&id, _)| id)
    }

    pub(crate) fn open_lots(&self, symbol: &str) -> impl Iterator<Item = &Trade> {
        self.open_lots
            .get(symbol)
            .into_iter()
            .flatten()
            .map(|&(_, id)| &self.trades[&id])
    }

    pub(crate) fn commit_order(&mut self, order: Order) -> Result<()> {
        if let Some(sqlite) = &mut self.sqlite {
            sqlite.commit(&order, None)?;
        }
        self.save_order(order);
        Ok(())
    }

    pub(crate) fn commit(
        &mut self,
        portfolio: Portfolio,
        position: Position,
        order: Order,
        trades: Vec<Trade>,
    ) -> Result<()> {
        let quote = Self::quote_position(&portfolio);
        if let Some(sqlite) = &mut self.sqlite {
            sqlite.commit(&order, Some((&portfolio, [&quote, &position], &trades)))?;
        }
        self.portfolio = portfolio;
        self.positions.insert(quote.symbol.clone(), quote);
        self.positions.insert(position.symbol.clone(), position);
        for trade in trades {
            self.save_trade(trade);
        }
        self.save_order(order);
        Ok(())
    }

    fn save_order(&mut self, order: Order) {
        if order.status.is_pending() {
            self.pending_orders.insert(order.id);
        } else {
            self.pending_orders.remove(&order.id);
        }
        self.orders.insert(order.id, order);
    }

    fn save_trade(&mut self, trade: Trade) {
        let key = (trade.opened_at, trade.opening_order_id);
        let lots = self.open_lots.entry(trade.symbol.clone()).or_default();
        if trade.status() == TradeStatus::Open {
            lots.insert(key);
        } else {
            lots.remove(&key);
        }
        self.trades.insert(trade.opening_order_id, trade);
    }
}

impl OrderRepository for TradingRepository {
    fn order(&self, id: OrderId) -> Option<&Order> {
        self.orders.get(&id)
    }

    fn orders(&self) -> impl Iterator<Item = &Order> {
        self.orders.values()
    }

    fn pending_orders(&self) -> impl Iterator<Item = &Order> {
        self.pending_orders.iter().map(|id| &self.orders[id])
    }
}

impl PositionRepository for TradingRepository {
    fn position(&self, symbol: &str) -> Option<&Position> {
        self.positions.get(symbol)
    }

    fn positions(&self) -> impl Iterator<Item = &Position> {
        self.positions.values()
    }
}

impl PortfolioRepository for TradingRepository {
    fn portfolio(&self) -> &Portfolio {
        &self.portfolio
    }
}

impl TradeLotRepository for TradingRepository {
    fn trade(&self, id: OrderId) -> Option<&Trade> {
        self.trades.get(&id)
    }

    fn trades(&self) -> impl Iterator<Item = &Trade> {
        self.trades.values()
    }
}
