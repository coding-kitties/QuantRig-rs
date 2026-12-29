//! Market data and trading models shared by services and backtest engines.

macro_rules! trading_enum {
    ($ty:ident, $($variant:ident => $name:literal),+) => {
        impl std::str::FromStr for $ty {
            type Err = &'static str;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                $(if value.eq_ignore_ascii_case($name) {
                    return Ok(Self::$variant);
                })+
                Err(concat!("invalid ", stringify!($ty)))
            }
        }

        impl std::fmt::Display for $ty {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(match self { $(Self::$variant => $name),+ })
            }
        }
    };
}

pub mod data_source;
pub mod order;
pub mod portfolio;
pub mod portfolio_snapshot;
pub mod position;
pub mod position_snapshot;
pub mod trade;

pub use data_source::{DataSource, DataType, MissingDataPolicy, TimeFrame};
pub use order::{
    Execution, Order, OrderDetails, OrderId, OrderRequest, OrderSide, OrderStatus, OrderType,
    RiskRule,
};
pub use portfolio::Portfolio;
pub use portfolio_snapshot::PortfolioSnapshot;
pub use position::Position;
pub use position_snapshot::PositionSnapshot;
pub use trade::{Trade, TradeRiskLevel, TradeSide, TradeStatus, TradeStopLoss, TradeTakeProfit};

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
