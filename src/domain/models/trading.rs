use serde::{Deserialize, Serialize};

/// Identifier assigned to an order within a trading session.
pub type OrderId = u64;

/// Direction of an order in a netting portfolio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrderSide {
    Buy,
    Sell,
    Short,
    Cover,
}

impl OrderSide {
    pub(crate) fn trade_side(self) -> TradeSide {
        match self {
            Self::Buy | Self::Sell => TradeSide::Long,
            Self::Short | Self::Cover => TradeSide::Short,
        }
    }

    pub(crate) fn is_entry(self) -> bool {
        matches!(self, Self::Buy | Self::Short)
    }
}

/// Execution conditions and the price used to calculate cash reservations.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum OrderType {
    /// Executes at the available market price; the estimate is for reservation only.
    Market {
        estimated_price: f64,
    },
    Limit {
        price: f64,
    },
    Stop {
        stop_price: f64,
    },
    StopLimit {
        stop_price: f64,
        limit_price: f64,
    },
}

impl OrderType {
    pub(crate) fn reservation_price(self) -> f64 {
        match self {
            Self::Market { estimated_price } => estimated_price,
            Self::Limit { price } => price,
            Self::Stop { stop_price } => stop_price,
            Self::StopLimit { limit_price, .. } => limit_price,
        }
    }
}

/// Status of an accepted simulation order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrderStatus {
    Open,
    Closed,
    Canceled,
    Expired,
    Rejected,
}

impl OrderStatus {
    /// Returns whether the order can still receive fills.
    pub fn is_pending(self) -> bool {
        self == Self::Open
    }
}

/// Parameters submitted to the order service. Prices use the portfolio's quote currency.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OrderRequest {
    pub symbol: String,
    pub side: OrderSide,
    pub order_type: OrderType,
    pub quantity: f64,
    /// Submission time in UTC Unix seconds.
    pub created_at: i64,
}

/// One incremental execution, not a cumulative exchange status update.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Execution {
    pub quantity: f64,
    pub price: f64,
    /// Nonnegative fee in the portfolio's quote currency.
    pub fee: f64,
    /// Execution time in UTC Unix seconds.
    pub timestamp: i64,
}

/// An accepted order and its accumulated execution totals.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Order {
    pub id: OrderId,
    pub request: OrderRequest,
    pub status: OrderStatus,
    pub filled_quantity: f64,
    pub filled_value: f64,
    pub fees: f64,
    pub updated_at: i64,
    /// Time a stop became eligible, independent of whether the order filled.
    pub triggered_at: Option<i64>,
    pub(crate) reserved_cash: f64,
    pub(crate) allocations: Vec<(OrderId, f64)>,
}

impl Order {
    /// Returns the unfilled quantity, including any remainder canceled at termination.
    pub fn remaining_quantity(&self) -> f64 {
        self.request.quantity - self.filled_quantity
    }
}

/// Direction of the position or trade lot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TradeSide {
    Long,
    Short,
}

/// Whether a lot still holds any units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TradeStatus {
    Open,
    Closed,
}

/// A FIFO lot created on the first fill of an opening order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trade {
    pub opening_order_id: OrderId,
    pub symbol: String,
    pub side: TradeSide,
    pub opened_at: i64,
    pub closed_at: Option<i64>,
    pub opened_quantity: f64,
    pub remaining_quantity: f64,
    /// Notional of the remaining units at their entry cost, excluding fees.
    pub remaining_cost: f64,
    /// Settled profit or loss, after allocated entry and exit fees.
    pub realized_pnl: f64,
    pub(crate) reserved_quantity: f64,
    pub(crate) remaining_entry_fees: f64,
}

impl Trade {
    /// Returns the lot's lifecycle status. Reserving an exit does not close it.
    pub fn status(&self) -> TradeStatus {
        if self.remaining_quantity > 0.0 {
            TradeStatus::Open
        } else {
            TradeStatus::Closed
        }
    }

    /// Returns the unreserved units available to another exit order.
    pub fn available_quantity(&self) -> f64 {
        (self.remaining_quantity - self.reserved_quantity).max(0.0)
    }
}

/// Net holdings and their remaining FIFO cost basis for one asset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub symbol: String,
    /// Positive for longs and negative for shorts; includes units reserved for exits.
    pub amount: f64,
    /// Entry notional of the remaining units, excluding fees.
    pub cost: f64,
    pub reserved_quantity: f64,
}

impl Position {
    /// Returns the absolute number of units not reserved by pending exits.
    pub fn available_quantity(&self) -> f64 {
        (self.amount.abs() - self.reserved_quantity).max(0.0)
    }
}

/// Cash and realized accounting for a backtest portfolio.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Portfolio {
    pub trading_symbol: String,
    pub initial_cash: f64,
    pub available_cash: f64,
    pub reserved_cash: f64,
    pub realized_pnl: f64,
    pub fees: f64,
}

impl Portfolio {
    /// Returns the cash balance including amounts reserved by pending orders.
    pub fn cash(&self) -> f64 {
        self.available_cash + self.reserved_cash
    }
}
