use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Order, OrderId, OrderSide, RiskRule};

/// Direction of the position or trade lot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TradeSide {
    #[serde(alias = "LONG")]
    Long,
    #[serde(alias = "SHORT")]
    Short,
}

trading_enum!(TradeSide, Long => "LONG", Short => "SHORT");

/// Whether a lot still holds any units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TradeStatus {
    #[serde(alias = "CREATED")]
    Created,
    #[serde(alias = "OPEN")]
    Open,
    #[serde(alias = "CLOSED")]
    Closed,
}

trading_enum!(TradeStatus, Created => "CREATED", Open => "OPEN", Closed => "CLOSED");

/// State common to stop losses and take profits. A favorable extreme is
/// the lowest observed price for shorts and the highest for longs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TradeRiskLevel {
    pub trade_id: OrderId,
    #[serde(flatten)]
    pub rule: RiskRule,
    pub open_price: f64,
    pub is_short: bool,
    pub high_water_mark: Option<f64>,
    pub high_water_mark_date: Option<i64>,
    pub active: bool,
    pub triggered: bool,
    pub triggered_at: Option<i64>,
    pub sell_amount: f64,
    pub sold_amount: f64,
    pub sales: Vec<(f64, i64)>,
    pub mirror_order_id: Option<String>,
    pub mirror_triggered: bool,
    pub mirror_triggered_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl TradeRiskLevel {
    fn new(trade: &Trade, rule: RiskRule) -> Self {
        Self {
            trade_id: trade.id,
            rule,
            open_price: trade.open_price,
            is_short: trade.is_short(),
            high_water_mark: None,
            high_water_mark_date: None,
            active: true,
            triggered: false,
            triggered_at: None,
            sell_amount: trade.opened_quantity * (rule.sell_percentage / 100.0),
            sold_amount: 0.0,
            sales: Vec::new(),
            mirror_order_id: None,
            mirror_triggered: false,
            mirror_triggered_at: None,
            created_at: trade.opened_at,
            updated_at: trade.opened_at,
        }
    }

    pub fn remaining_sell_amount(&self) -> f64 {
        if self.active {
            (self.sell_amount - self.sold_amount).max(0.0)
        } else {
            0.0
        }
    }

    pub fn add_sell_price(&mut self, price: f64, date: i64) {
        self.sales.push((price, date));
    }

    pub fn remove_sell_price(&mut self, price: f64, date: i64) {
        if let Some(index) = self.sales.iter().position(|&sale| sale == (price, date)) {
            self.sales.remove(index);
        }
    }

    fn direction(&self) -> f64 {
        if self.is_short { -1.0 } else { 1.0 }
    }

    fn target(&self) -> f64 {
        self.open_price * (1.0 + self.direction() * (self.rule.percentage / 100.0))
    }

    fn pullback(&self) -> f64 {
        self.high_water_mark.unwrap_or(self.open_price)
            * (1.0 - self.direction() * (self.rule.percentage / 100.0))
    }

    fn observe(&mut self, price: f64, timestamp: i64) {
        self.updated_at = timestamp;
        if self
            .high_water_mark
            .is_none_or(|mark| self.direction() * (price - mark) > 0.0)
        {
            self.high_water_mark = Some(price);
            self.high_water_mark_date = Some(timestamp);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TradeStopLoss {
    #[serde(flatten)]
    pub level: TradeRiskLevel,
    pub stop_loss_price: f64,
}

impl TradeStopLoss {
    pub fn new(trade: &Trade, rule: RiskRule) -> Self {
        let mut level = TradeRiskLevel::new(trade, rule);
        level.observe(trade.open_price, trade.opened_at);
        Self {
            stop_loss_price: level.pullback(),
            level,
        }
    }

    pub fn update_with_last_reported_price(&mut self, price: f64, timestamp: i64) {
        if self.level.remaining_sell_amount() > 0.0 {
            self.level.observe(price, timestamp);
            if self.level.rule.trailing {
                self.stop_loss_price = self.level.pullback();
            }
        }
    }

    pub fn has_triggered(&mut self, price: f64) -> bool {
        self.update_with_last_reported_price(price, self.level.updated_at);
        self.level.remaining_sell_amount() > 0.0
            && self.level.direction() * (price - self.stop_loss_price) <= 0.0
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TradeTakeProfit {
    #[serde(flatten)]
    pub level: TradeRiskLevel,
    /// A trailing target arms only after the initial threshold is reached.
    pub take_profit_price: Option<f64>,
}

impl TradeTakeProfit {
    pub fn new(trade: &Trade, rule: RiskRule) -> Self {
        let level = TradeRiskLevel::new(trade, rule);
        Self {
            take_profit_price: (!rule.trailing).then(|| level.target()),
            level,
        }
    }

    pub fn update_with_last_reported_price(&mut self, price: f64, timestamp: i64) {
        if self.level.remaining_sell_amount() > 0.0
            && self.level.direction() * (price - self.level.target()) >= 0.0
        {
            self.level.observe(price, timestamp);
            if self.level.rule.trailing {
                self.take_profit_price = Some(self.level.pullback());
            }
        }
    }

    pub fn has_triggered(&mut self, price: f64) -> bool {
        self.update_with_last_reported_price(price, self.level.updated_at);
        self.level.remaining_sell_amount() > 0.0
            && self.take_profit_price.is_some_and(|target| {
                let change = self.level.direction() * (price - target);
                if self.level.rule.trailing {
                    change < 0.0
                } else {
                    change >= 0.0
                }
            })
    }
}

/// A FIFO lot created on the first fill of an opening order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trade {
    pub id: u64,
    pub opening_order_id: OrderId,
    /// Snapshots at the latest fill affecting this lot, opening order first.
    pub orders: Vec<Order>,
    pub symbol: String,
    pub trading_symbol: String,
    pub strategy_id: Option<String>,
    pub metadata: Map<String, Value>,
    pub side: TradeSide,
    pub opened_at: i64,
    pub closed_at: Option<i64>,
    pub updated_at: Option<i64>,
    pub open_price: f64,
    /// Total entry notional across fills, never reduced by exits.
    pub cost: f64,
    pub total_fees: f64,
    pub last_reported_price: Option<f64>,
    pub last_reported_price_datetime: Option<i64>,
    pub high_water_mark: Option<f64>,
    pub high_water_mark_datetime: Option<i64>,
    pub low_water_mark: Option<f64>,
    pub low_water_mark_datetime: Option<i64>,
    pub stop_losses: Vec<TradeStopLoss>,
    pub take_profits: Vec<TradeTakeProfit>,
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
    pub(crate) fn link_risk_levels(&mut self) {
        for stop in &mut self.stop_losses {
            stop.level.trade_id = self.id;
        }
        for target in &mut self.take_profits {
            target.level.trade_id = self.id;
        }
    }

    /// Creates an unsettled trade linked to an opening order.
    pub fn from_order(order: &Order, opened_at: i64) -> Self {
        Self {
            id: 0,
            opening_order_id: order.id,
            orders: vec![order.clone()],
            symbol: order.request.symbol.clone(),
            trading_symbol: order.trading_symbol.clone(),
            metadata: order.details.metadata.clone(),
            strategy_id: order.strategy_id().map(str::to_owned),
            side: order.request.side.trade_side(),
            opened_at,
            closed_at: None,
            updated_at: None,
            open_price: 0.0,
            cost: 0.0,
            total_fees: 0.0,
            last_reported_price: None,
            last_reported_price_datetime: None,
            high_water_mark: None,
            high_water_mark_datetime: None,
            low_water_mark: None,
            low_water_mark_datetime: None,
            stop_losses: Vec::new(),
            take_profits: Vec::new(),
            opened_quantity: 0.0,
            remaining_quantity: 0.0,
            remaining_cost: 0.0,
            realized_pnl: 0.0,
            reserved_quantity: 0.0,
            remaining_entry_fees: 0.0,
        }
    }

    pub fn id(&self) -> OrderId {
        self.id
    }

    pub fn symbol(&self) -> String {
        format!("{}/{}", self.symbol, self.trading_symbol).to_ascii_uppercase()
    }

    pub fn is_short(&self) -> bool {
        self.side == TradeSide::Short
    }

    pub fn buy_order(&self) -> Option<&Order> {
        self.orders
            .iter()
            .find(|o| o.request.side == OrderSide::Buy)
    }

    pub fn closed_prices(&self) -> Vec<f64> {
        self.orders
            .iter()
            .filter(|o| !o.request.side.is_entry() && o.filled_quantity > 0.0)
            .map(|o| o.filled_value / o.filled_quantity)
            .collect()
    }

    /// Requested opening amount, including any unfilled units.
    pub fn amount(&self) -> f64 {
        self.orders
            .first()
            .filter(|o| o.id == self.opening_order_id)
            .map_or(self.opened_quantity, |o| o.request.quantity)
    }

    pub fn remaining(&self) -> f64 {
        (self.amount() - self.opened_quantity).max(0.0)
    }

    /// Elapsed hours at closure or the most recent update.
    pub fn duration(&self) -> Option<f64> {
        let end = self.closed_at.or(self.updated_at)?;
        Some((end as i128 - self.opened_at as i128) as f64 / 3600.0)
    }

    pub fn size(&self) -> f64 {
        self.amount() * self.open_price
    }

    fn price_change(&self) -> f64 {
        let delta = self.last_reported_price.unwrap_or(self.open_price) - self.open_price;
        if self.is_short() { -delta } else { delta }
    }

    pub fn change(&self) -> f64 {
        if self.status() == TradeStatus::Closed {
            self.realized_pnl
        } else {
            self.opened_quantity * self.price_change()
        }
    }

    pub fn net_gain_absolute(&self) -> f64 {
        self.realized_pnl + self.available_quantity() * self.price_change()
    }

    pub fn net_gain_percentage(&self) -> f64 {
        if self.cost == 0.0 {
            return 0.0;
        }
        self.net_gain_absolute() / self.cost * 100.0
    }

    pub fn percentage_change(&self) -> f64 {
        if self.status() == TradeStatus::Closed {
            return self.net_gain_percentage();
        }
        let cost = self.available_quantity() * self.open_price;
        if self.last_reported_price.is_none() || cost == 0.0 {
            return 0.0;
        }
        self.net_gain_absolute() / cost * 100.0
    }

    pub fn update_price(&mut self, price: f64, timestamp: i64) {
        self.updated_at = Some(timestamp);
        self.last_reported_price = Some(price);
        self.last_reported_price_datetime = Some(timestamp);
        if self.high_water_mark.is_none_or(|mark| price > mark) {
            self.high_water_mark = Some(price);
            self.high_water_mark_datetime = Some(timestamp);
        }
        if self.low_water_mark.is_none_or(|mark| price < mark) {
            self.low_water_mark = Some(price);
            self.low_water_mark_datetime = Some(timestamp);
        }
        for stop in &mut self.stop_losses {
            stop.update_with_last_reported_price(price, timestamp);
        }
        for target in &mut self.take_profits {
            target.update_with_last_reported_price(price, timestamp);
        }
    }

    pub(crate) fn record_order(&mut self, order: &Order) {
        let mut snapshot = order.clone();
        snapshot.allocations.clear();
        if let Some(previous) = self.orders.iter_mut().find(|o| o.id == order.id) {
            *previous = snapshot;
        } else {
            self.orders.push(snapshot);
        }
    }

    pub(crate) fn apply_entry_rules(&mut self, order: &Order) {
        if self.stop_losses.is_empty() && self.take_profits.is_empty() {
            self.stop_losses = order
                .details
                .pending_stop_losses
                .iter()
                .map(|&rule| TradeStopLoss::new(self, rule))
                .collect();
            self.take_profits = order
                .details
                .pending_take_profits
                .iter()
                .map(|&rule| TradeTakeProfit::new(self, rule))
                .collect();
            return;
        }
        // Reprice fixed levels at the volume-weighted entry, preserving any
        // favorable extreme already reached by a trailing rule.
        for stop in &mut self.stop_losses {
            stop.level.open_price = self.open_price;
            stop.level.sell_amount =
                self.opened_quantity * (stop.level.rule.sell_percentage / 100.0);
            if !stop.level.rule.trailing {
                stop.stop_loss_price = self.open_price
                    * (1.0 - stop.level.direction() * (stop.level.rule.percentage / 100.0));
            }
        }
        for target in &mut self.take_profits {
            target.level.open_price = self.open_price;
            target.level.sell_amount =
                self.opened_quantity * (target.level.rule.sell_percentage / 100.0);
            if !target.level.rule.trailing {
                target.take_profit_price = Some(target.level.target());
            }
        }
    }

    pub(crate) fn close(&mut self, timestamp: i64) {
        self.closed_at = Some(timestamp);
        for stop in &mut self.stop_losses {
            stop.level.active = false;
        }
        for target in &mut self.take_profits {
            target.level.active = false;
        }
    }

    /// Returns the lot's lifecycle status. Reserving an exit does not close it.
    pub fn status(&self) -> TradeStatus {
        if self.opened_quantity == 0.0 {
            TradeStatus::Created
        } else if self.remaining_quantity > 0.0 {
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
