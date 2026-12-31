use std::collections::{HashMap, VecDeque};

use crate::domain::backtesting::BacktestResult;
use crate::domain::models::{
    Execution, Order, OrderRequest, OrderSide, OrderStatus, OrderType, Trade,
};
use crate::domain::{BacktestError, Result};
use crate::services::trading::{TradeService, subtract};
use crate::strategies::Signal;

impl BacktestResult {
    /// Materialize domain orders only when requested, not in every parameter sweep.
    pub fn orders(&self) -> Result<Vec<Order>> {
        self.fills
            .iter()
            .enumerate()
            .map(|(index, fill)| {
                let (side, reason) = match fill.signal {
                    Signal::OpenLong => (OrderSide::Buy, "buy_signal"),
                    Signal::ScaleIn => (OrderSide::Buy, "scale_in"),
                    Signal::ScaleOut => (OrderSide::Sell, "scale_out"),
                    Signal::CloseLong => (OrderSide::Sell, "sell_signal"),
                    Signal::OpenShort => (OrderSide::Short, "short_signal"),
                    Signal::CloseShort => (OrderSide::Cover, "cover_signal"),
                    Signal::Hold => return Err(BacktestError::InvalidInput("a hold cannot fill")),
                };
                if !fill.quantity.is_finite()
                    || fill.quantity <= 0.
                    || !fill.price.is_finite()
                    || fill.price <= 0.
                {
                    return Err(BacktestError::InvalidAccountValue);
                }
                let mut order = Order::new(
                    OrderRequest {
                        symbol: fill.symbol.clone(),
                        side,
                        quantity: fill.quantity,
                        created_at: fill.timestamp,
                        order_type: OrderType::Market {
                            estimated_price: fill.price,
                        },
                    },
                    &self.trading_symbol,
                );
                order.id = index as u64 + 1;
                order.portfolio_id = 1;
                order.position_id = fill.position_id;
                order.status = OrderStatus::Closed;
                order.filled_quantity = fill.quantity;
                order.filled_value = fill.quantity * fill.price;
                order.fees = fill.fee;
                order.order_fee_currency = Some(self.trading_symbol.clone());
                order.details.slippage = Some(fill.slippage);
                order.details.strategy_id = Some(fill.strategy_id.clone());
                let reason = if fill.source.ends_with(":risk") {
                    "risk"
                } else {
                    reason
                };
                order
                    .details
                    .metadata
                    .insert("order_reason".into(), reason.into());
                order
                    .details
                    .metadata
                    .insert("source".into(), fill.source.clone().into());
                if let Some(trace) = &fill.decision_trace {
                    order.details.metadata.insert(
                        "decision_trace".into(),
                        serde_json::to_value(trace)
                            .map_err(|e| BacktestError::BacktestStorage(e.to_string()))?,
                    );
                }
                Ok(order)
            })
            .collect()
    }

    /// Reconstruct one trade per entry, matching exits to open lots in FIFO order.
    pub fn trades(&self) -> Result<Vec<Trade>> {
        let mut trades = Vec::new();
        let mut queues: HashMap<(u64, bool), VecDeque<usize>> = HashMap::new();
        for (order, fill) in self.orders()?.into_iter().zip(&self.fills) {
            let side = order.request.side;
            let queue = queues
                .entry((
                    order.position_id,
                    matches!(side, OrderSide::Short | OrderSide::Cover),
                ))
                .or_default();
            if side.is_entry() {
                let mut trade = Trade::from_order(&order, fill.timestamp);
                trade.id = order.id;
                trade.opened_quantity = fill.quantity;
                trade.remaining_quantity = fill.quantity;
                trade.open_price = fill.price;
                trade.cost = order.filled_value;
                trade.remaining_cost = order.filled_value;
                trade.remaining_entry_fees = fill.fee;
                trade.total_fees = fill.fee;
                trade.update_price(fill.price, fill.timestamp);
                queue.push_back(trades.len());
                trades.push(trade);
            } else {
                let execution = Execution {
                    price: fill.price,
                    fee: fill.fee,
                    quantity: fill.quantity,
                    timestamp: fill.timestamp,
                };
                let mut remaining = fill.quantity;
                while remaining > 0. {
                    let index = *queue
                        .front()
                        .ok_or(BacktestError::InvalidInput("exit without an open lot"))?;
                    let trade = &mut trades[index];
                    let quantity = remaining.min(trade.remaining_quantity);
                    TradeService::settle_exit(trade, execution, quantity);
                    trade.orders.push(order.clone());
                    remaining = subtract(remaining, quantity);
                    if trade.remaining_quantity == 0. {
                        queue.pop_front();
                    }
                }
            }
        }
        Ok(trades)
    }
}
