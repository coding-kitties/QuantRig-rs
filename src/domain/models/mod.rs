//! Market data shared by strategies and backtest engines.

mod trading;

pub use trading::{
    Execution, Order, OrderId, OrderRequest, OrderSide, OrderStatus, OrderType, Portfolio,
    Position, Trade, TradeSide, TradeStatus,
};

/// A price bar timestamped in Unix seconds (UTC).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub timestamp: i64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
}

impl Bar {
    /// Creates a bar at `timestamp` (Unix seconds, UTC) with its high, low,
    /// and close all set to `close`. Use this for close-only input data.
    pub fn from_close(timestamp: i64, close: f64) -> Self {
        Self {
            timestamp,
            high: close,
            low: close,
            close,
        }
    }
}
