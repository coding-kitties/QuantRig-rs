use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::TradeSide;

/// Identifier assigned to an order across all portfolios in the same store.
pub type OrderId = u64;

/// Direction of an order in a netting portfolio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrderSide {
    #[serde(alias = "BUY")]
    Buy,
    #[serde(alias = "SELL")]
    Sell,
    #[serde(alias = "SHORT")]
    Short,
    #[serde(alias = "COVER")]
    Cover,
}

trading_enum!(OrderSide, Buy => "BUY", Sell => "SELL", Short => "SHORT", Cover => "COVER");

impl OrderSide {
    pub fn trade_side(self) -> TradeSide {
        match self {
            Self::Buy | Self::Sell => TradeSide::Long,
            Self::Short | Self::Cover => TradeSide::Short,
        }
    }

    pub fn is_entry(self) -> bool {
        matches!(self, Self::Buy | Self::Short)
    }
}

/// Execution conditions and the price used to calculate cash reservations.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum OrderType {
    /// Executes at the available market price; the estimate is for reservation only.
    #[serde(alias = "MARKET")]
    Market { estimated_price: f64 },
    #[serde(alias = "LIMIT")]
    Limit { price: f64 },
    #[serde(alias = "STOP")]
    Stop { stop_price: f64 },
    #[serde(alias = "STOP_LIMIT")]
    StopLimit { stop_price: f64, limit_price: f64 },
}

impl OrderType {
    pub fn reservation_price(self) -> f64 {
        match self {
            Self::Market { estimated_price } => estimated_price,
            Self::Limit { price } => price,
            Self::Stop { stop_price } => stop_price,
            Self::StopLimit { limit_price, .. } => limit_price,
        }
    }

    pub fn stop_price(self) -> Option<f64> {
        match self {
            Self::Stop { stop_price } | Self::StopLimit { stop_price, .. } => Some(stop_price),
            _ => None,
        }
    }

    pub fn limit_price(self) -> Option<f64> {
        match self {
            Self::Limit { price } => Some(price),
            Self::StopLimit { limit_price, .. } => Some(limit_price),
            _ => None,
        }
    }
}

impl std::fmt::Display for OrderType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Market { .. } => "MARKET",
            Self::Limit { .. } => "LIMIT",
            Self::Stop { .. } => "STOP",
            Self::StopLimit { .. } => "STOP_LIMIT",
        })
    }
}

/// Status of an accepted simulation order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrderStatus {
    #[serde(alias = "CREATED")]
    Created,
    #[serde(alias = "OPEN")]
    Open,
    #[serde(alias = "CLOSED")]
    Closed,
    #[serde(alias = "CANCELED")]
    Canceled,
    #[serde(alias = "EXPIRED")]
    Expired,
    #[serde(alias = "REJECTED")]
    Rejected,
}

trading_enum!(OrderStatus, Created => "CREATED", Open => "OPEN", Closed => "CLOSED",
    Canceled => "CANCELED", Expired => "EXPIRED", Rejected => "REJECTED");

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

/// A rule queued until the opening order fills.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RiskRule {
    pub percentage: f64,
    #[serde(default)]
    pub trailing: bool,
    #[serde(default = "full_percentage")]
    pub sell_percentage: f64,
    #[serde(default)]
    pub mirror_on_exchange: bool,
}

fn full_percentage() -> f64 {
    100.0
}

impl RiskRule {
    pub fn new(percentage: f64) -> Self {
        Self {
            percentage,
            trailing: false,
            sell_percentage: 100.0,
            mirror_on_exchange: false,
        }
    }
}

/// Optional submission details, kept separate to preserve simple order requests.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrderDetails {
    pub external_id: Option<String>,
    pub strategy_id: Option<String>,
    pub metadata: Map<String, Value>,
    pub order_fee_rate: Option<f64>,
    pub slippage: Option<f64>,
    pub pending_stop_losses: Vec<RiskRule>,
    pub pending_take_profits: Vec<RiskRule>,
}

impl OrderDetails {
    pub fn strategy_id(&self) -> Option<&str> {
        self.strategy_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .or_else(|| self.metadata.get("strategy_id")?.as_str())
    }

    pub(crate) fn normalize(&mut self) {
        self.strategy_id = self.strategy_id().map(str::to_owned);
        let Some(mut trace) = self
            .metadata
            .get("decision_trace")
            .or_else(|| self.metadata.get("score_card"))
            .cloned()
        else {
            return;
        };
        if let Some(object) = trace.as_object_mut() {
            let version = object
                .get("decision_trace_version")
                .or_else(|| object.get("score_card_version"))
                .cloned()
                .unwrap_or(Value::from(1));
            object.insert("decision_trace_version".into(), version.clone());
            object.insert("score_card_version".into(), version);
        }
        self.metadata.insert("decision_trace".into(), trace.clone());
        self.metadata.insert("score_card".into(), trace);
    }
}

/// An accepted order and its accumulated execution totals.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Order {
    pub id: OrderId,
    pub position_id: u64,
    pub portfolio_id: u64,
    pub trading_symbol: String,
    #[serde(flatten)]
    pub details: OrderDetails,
    pub request: OrderRequest,
    pub status: OrderStatus,
    pub filled_quantity: f64,
    pub filled_value: f64,
    pub fees: f64,
    pub order_fee_currency: Option<String>,
    pub available_amount: Option<f64>,
    pub updated_at: i64,
    /// Time a stop became eligible, independent of whether the order filled.
    pub triggered_at: Option<i64>,
    pub(crate) reserved_cash: f64,
    pub(crate) allocations: Vec<(OrderId, f64)>,
}

impl Order {
    /// Creates a detached order. A standalone repository assigns its ID on insertion.
    pub fn new(mut request: OrderRequest, trading_symbol: impl Into<String>) -> Self {
        request.symbol.make_ascii_uppercase();
        Self {
            id: 0,
            position_id: 0,
            portfolio_id: 0,
            trading_symbol: trading_symbol.into().to_ascii_uppercase(),
            details: OrderDetails::default(),
            updated_at: request.created_at,
            request,
            status: OrderStatus::Created,
            filled_quantity: 0.0,
            filled_value: 0.0,
            fees: 0.0,
            order_fee_currency: None,
            available_amount: None,
            triggered_at: None,
            reserved_cash: 0.0,
            allocations: Vec::new(),
        }
    }

    pub fn strategy_id(&self) -> Option<&str> {
        self.details.strategy_id()
    }

    pub fn symbol(&self) -> String {
        format!("{}/{}", self.request.symbol, self.trading_symbol).to_ascii_uppercase()
    }

    pub fn is_stop_order(&self) -> bool {
        self.request.order_type.stop_price().is_some()
    }

    pub fn is_triggered(&self) -> bool {
        self.triggered_at.is_some()
    }

    pub fn estimated_price(&self) -> Option<f64> {
        match self.request.order_type {
            OrderType::Market { estimated_price } => Some(estimated_price),
            _ => self.details.metadata.get("estimated_price")?.as_f64(),
        }
    }

    pub fn price(&self) -> Option<f64> {
        self.request.order_type.limit_price().or_else(|| {
            (self.filled_quantity > 0.0).then(|| self.filled_value / self.filled_quantity)
        })
    }

    pub fn reservation_price(&self) -> f64 {
        self.request.order_type.reservation_price()
    }

    pub fn size(&self) -> f64 {
        self.request.quantity * self.reservation_price()
    }

    pub fn available_amount(&self) -> f64 {
        self.available_amount.unwrap_or(self.filled_quantity)
    }

    /// Returns the unfilled quantity, including any remainder canceled at termination.
    pub fn remaining_quantity(&self) -> f64 {
        self.request.quantity - self.filled_quantity
    }
}
