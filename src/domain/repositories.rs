//! Read contracts for trading data. Writes are coordinated across repositories.

use super::models::{Order, OrderId, Portfolio, Position, Trade};

/// Reads the orders of one trading session.
pub trait OrderRepository {
    /// Returns the order identified by `id`, if present.
    fn order(&self, id: OrderId) -> Option<&Order>;
    /// Returns all accepted orders in submission order.
    fn orders(&self) -> impl Iterator<Item = &Order>;
    /// Returns orders that may still fill, in submission order.
    fn pending_orders(&self) -> impl Iterator<Item = &Order>;
}

/// Reads the positions of one trading session.
pub trait PositionRepository {
    /// Returns the position for `symbol`, if present.
    fn position(&self, symbol: &str) -> Option<&Position>;
    /// Returns all known positions, including flat positions.
    fn positions(&self) -> impl Iterator<Item = &Position>;
}

/// Reads the portfolio of one trading session.
pub trait PortfolioRepository {
    /// Returns current balances, realized P&L, and fees.
    fn portfolio(&self) -> &Portfolio;
}

/// Reads accounting lots, distinct from the backtest's strategy-facing fill repository.
pub trait TradeLotRepository {
    /// Returns the lot opened by `id`, if present.
    fn trade(&self, id: OrderId) -> Option<&Trade>;
    /// Returns all lots, including closed ones, by opening order ID.
    fn trades(&self) -> impl Iterator<Item = &Trade>;
}
