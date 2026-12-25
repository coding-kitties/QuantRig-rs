use crate::domain::models::{
    Bar, Execution, Order, OrderId, OrderRequest, OrderSide, OrderStatus, OrderType,
};
use crate::domain::repositories::{OrderRepository, PortfolioRepository};
use crate::domain::{BacktestError, Result};
use crate::infrastructure::repositories::trading::TradingRepository;

use super::{PositionService, TradeService, finite, near, positive, subtract};

/// Validates and settles orders against a single simulation ledger.
pub struct OrderService<'a>(&'a mut TradingRepository);

impl<'a> OrderService<'a> {
    pub(crate) fn new(repository: &'a mut TradingRepository) -> Self {
        Self(repository)
    }

    /// Returns an order by its session-local identifier.
    pub fn get(&self, id: OrderId) -> Option<&Order> {
        self.0.order(id)
    }

    /// Returns all accepted orders in submission order.
    pub fn all(&self) -> impl Iterator<Item = &Order> {
        self.0.orders()
    }

    /// Returns orders that can still receive fills, in submission order.
    pub fn pending(&self) -> impl Iterator<Item = &Order> {
        self.0.pending_orders()
    }

    /// Accepts `request` and returns its ID after reserving cash or FIFO exit lots.
    ///
    /// Returns an error without accepting the order if the request is invalid,
    /// funds or units are unavailable, or it would open opposing positions.
    pub fn submit(&mut self, request: OrderRequest) -> Result<OrderId> {
        self.submit_internal(request, false)
    }

    /// Applies one incremental `execution` to `id`, returning the updated order.
    ///
    /// Invalid or oversized fills, insufficient cash, or accounting overflow
    /// leave the order, positions, trades, and portfolio unchanged.
    pub fn fill(&mut self, id: OrderId, execution: Execution) -> Result<&Order> {
        self.fill_internal(id, execution, false)
    }

    /// Cancels the unfilled remainder of `id` and releases its reservations.
    pub fn cancel(&mut self, id: OrderId, timestamp: i64) -> Result<()> {
        self.terminate(id, timestamp, OrderStatus::Canceled)
    }

    /// Expires the unfilled remainder of `id` and releases its reservations.
    pub fn expire(&mut self, id: OrderId, timestamp: i64) -> Result<()> {
        self.terminate(id, timestamp, OrderStatus::Expired)
    }

    /// Rejects the unfilled remainder of `id` and releases its reservations.
    pub fn reject(&mut self, id: OrderId, timestamp: i64) -> Result<()> {
        self.terminate(id, timestamp, OrderStatus::Rejected)
    }

    /// Evaluates pending orders for `symbol` against `bar`, returning filled IDs.
    ///
    /// Each touched order fills its remaining quantity with no fee. Market
    /// orders fill at the close; limits and stops use their configured price.
    /// A stop-limit's trigger bar does not also fill it because OHLC does not
    /// establish whether the trigger or limit was touched first.
    ///
    /// Orders settle independently in submission order; if a settlement
    /// fails, earlier orders on the bar remain settled.
    pub fn process_bar(&mut self, symbol: &str, bar: Bar) -> Result<Vec<OrderId>> {
        if !positive(bar.low)
            || !positive(bar.close)
            || !positive(bar.high)
            || bar.low > bar.close
            || bar.close > bar.high
        {
            return Err(BacktestError::InvalidInput("invalid execution bar prices"));
        }
        let ids: Vec<_> = self
            .pending()
            .filter(|order| order.request.symbol == symbol && bar.timestamp >= order.updated_at)
            .map(|order| order.id)
            .collect();
        let mut filled = Vec::new();
        for id in ids {
            let order = self.0.order(id).expect("pending order is indexed");
            let buys = matches!(order.request.side, OrderSide::Buy | OrderSide::Cover);
            let limit_hit = |price| {
                if buys {
                    bar.low <= price
                } else {
                    bar.high >= price
                }
            };
            let stop_hit = |price| {
                if buys {
                    bar.high >= price
                } else {
                    bar.low <= price
                }
            };
            let price = match order.request.order_type {
                OrderType::Market { .. } => Some(bar.close),
                OrderType::Limit { price } => limit_hit(price).then_some(price),
                OrderType::Stop { .. } if order.triggered_at.is_some() => Some(bar.close),
                OrderType::Stop { stop_price } => stop_hit(stop_price).then_some(stop_price),
                OrderType::StopLimit {
                    stop_price,
                    limit_price,
                } => match order.triggered_at {
                    Some(time) if bar.timestamp > time => {
                        limit_hit(limit_price).then_some(limit_price)
                    }
                    None if stop_hit(stop_price) => {
                        let mut order = order.clone();
                        order.triggered_at = Some(bar.timestamp);
                        order.updated_at = bar.timestamp;
                        self.0.commit_order(order)?;
                        None
                    }
                    _ => None,
                },
            };
            if let Some(price) = price {
                let quantity = self
                    .0
                    .order(id)
                    .expect("pending order is indexed")
                    .remaining_quantity();
                self.fill(
                    id,
                    Execution {
                        quantity,
                        price,
                        fee: 0.0,
                        timestamp: bar.timestamp,
                    },
                )?;
                filled.push(id);
            }
        }
        Ok(filled)
    }

    pub(crate) fn execute_at_close(
        &mut self,
        symbol: &str,
        side: OrderSide,
        quantity: f64,
        bar: Bar,
    ) -> Result<()> {
        // The vector engine must be able to realize an underwater short's loss.
        let allow_cover_deficit = side == OrderSide::Cover;
        let id = self.submit_internal(
            OrderRequest {
                symbol: symbol.into(),
                side,
                order_type: OrderType::Market {
                    estimated_price: bar.close,
                },
                quantity,
                created_at: bar.timestamp,
            },
            allow_cover_deficit,
        )?;
        self.fill_internal(
            id,
            Execution {
                price: bar.close,
                quantity,
                fee: 0.0,
                timestamp: bar.timestamp,
            },
            allow_cover_deficit,
        )?;
        Ok(())
    }

    fn submit_internal(
        &mut self,
        request: OrderRequest,
        allow_cover_deficit: bool,
    ) -> Result<OrderId> {
        let side = request.side;
        let price = request.order_type.reservation_price();
        if request.symbol.trim().is_empty()
            || request.symbol == self.0.portfolio().trading_symbol
            || !positive(request.quantity)
            || !positive(price)
        {
            return Err(BacktestError::InvalidInput(
                "invalid order symbol, quantity, or price",
            ));
        }
        if let OrderType::StopLimit {
            stop_price,
            limit_price,
        } = request.order_type
        {
            let buys = matches!(side, OrderSide::Buy | OrderSide::Cover);
            if !positive(stop_price)
                || (buys && limit_price < stop_price)
                || (!buys && limit_price > stop_price)
            {
                return Err(BacktestError::InvalidInput(
                    "invalid stop-limit price relative to stop",
                ));
            }
        }
        let mut position = PositionService::new(self.0).current(&request.symbol);
        if side.is_entry()
            && (opposes(side, position.amount)
                || self.pending().any(|order| {
                    order.request.symbol == request.symbol
                        && order.request.side.is_entry()
                        && order.request.side != side
                }))
        {
            return Err(BacktestError::InvalidInput(
                "opposing entries require hedge mode",
            ));
        }
        let id = self
            .0
            .last_order_id()
            .map_or(Some(1), |id| id.checked_add(1))
            .ok_or(BacktestError::InvalidInput("order identifier exhausted"))?;
        let mut portfolio = self.0.portfolio().clone();
        let mut reserved_cash = 0.0;
        if side != OrderSide::Sell {
            let required = request.quantity * price;
            finite(&[required])?;
            if allow_cover_deficit || near(required, portfolio.available_cash) {
                reserved_cash = required.min(portfolio.available_cash.max(0.0));
            } else if required <= portfolio.available_cash {
                reserved_cash = required;
            } else {
                return Err(BacktestError::InvalidInput(
                    "insufficient cash for order reservation",
                ));
            }
            portfolio.available_cash = subtract(portfolio.available_cash, reserved_cash);
            portfolio.reserved_cash += reserved_cash;
        }
        let timestamp = request.created_at;
        let mut order = Order {
            id,
            request,
            status: OrderStatus::Open,
            filled_quantity: 0.0,
            filled_value: 0.0,
            fees: 0.0,
            updated_at: timestamp,
            triggered_at: None,
            reserved_cash,
            allocations: Vec::new(),
        };
        let lots = if side.is_entry() {
            Vec::new()
        } else {
            let lots = TradeService::new(self.0).reserve(&mut order)?;
            position.reserved_quantity += order.request.quantity;
            lots
        };
        self.0.commit(portfolio, position, order, lots)?;
        Ok(id)
    }

    fn fill_internal(
        &mut self,
        id: OrderId,
        mut execution: Execution,
        allow_cover_deficit: bool,
    ) -> Result<&Order> {
        let mut order = self.pending_at(id, execution.timestamp)?;
        let remaining = order.remaining_quantity();
        if !positive(execution.quantity)
            || !positive(execution.price)
            || !execution.fee.is_finite()
            || execution.fee < 0.0
        {
            return Err(BacktestError::InvalidInput(
                "invalid fill quantity, price, or fee",
            ));
        }
        let complete = near(execution.quantity, remaining);
        if complete {
            execution.quantity = remaining;
        } else if execution.quantity > remaining {
            return Err(BacktestError::InvalidInput(
                "fill exceeds remaining order quantity",
            ));
        }
        let side = order.request.side;
        let buys = matches!(side, OrderSide::Buy | OrderSide::Cover);
        let order_type = order.request.order_type;
        if matches!(
            order_type,
            OrderType::Limit { .. } | OrderType::StopLimit { .. }
        ) {
            let limit = order_type.reservation_price();
            if (buys && execution.price > limit) || (!buys && execution.price < limit) {
                return Err(BacktestError::InvalidInput(
                    "fill price violates order limit",
                ));
            }
        }
        let notional = execution.quantity * execution.price;
        finite(&[notional])?;
        let release = if complete {
            order.reserved_cash
        } else {
            (execution.quantity * order_type.reservation_price()).min(order.reserved_cash)
        };
        let settlement = TradeService::new(self.0).settle(&mut order, execution, notional)?;
        let mut position = PositionService::new(self.0).current(&order.request.symbol);
        PositionService::settle(
            &mut position,
            side,
            execution.quantity,
            settlement.cost_basis,
        )?;

        let mut portfolio = self.0.portfolio().clone();
        let before_payment = portfolio.available_cash + release;
        let payment = if buys { notional } else { -notional } + execution.fee;
        let available = subtract(before_payment, payment);
        if buys && available < 0.0 && !allow_cover_deficit {
            return Err(BacktestError::InvalidInput(
                "insufficient cash to settle fill and fee",
            ));
        }
        portfolio.available_cash = available;
        portfolio.reserved_cash = subtract(portfolio.reserved_cash, release);
        portfolio.realized_pnl += settlement.realized_pnl;
        portfolio.fees += execution.fee;
        order.reserved_cash = subtract(order.reserved_cash, release);
        order.filled_quantity = if complete {
            order.request.quantity
        } else {
            order.filled_quantity + execution.quantity
        };
        order.filled_value += notional;
        order.fees += execution.fee;
        order.updated_at = execution.timestamp;
        if matches!(
            order_type,
            OrderType::Stop { .. } | OrderType::StopLimit { .. }
        ) {
            order.triggered_at.get_or_insert(execution.timestamp);
        }
        if complete {
            order.status = OrderStatus::Closed;
        }
        finite(&[
            portfolio.cash(),
            portfolio.available_cash,
            portfolio.realized_pnl,
            portfolio.fees,
            order.filled_value,
            order.fees,
        ])?;
        self.0.commit(portfolio, position, order, settlement.lots)?;
        Ok(self.0.order(id).expect("committed order is indexed"))
    }

    fn terminate(&mut self, id: OrderId, timestamp: i64, status: OrderStatus) -> Result<()> {
        let mut order = self.pending_at(id, timestamp)?;
        let mut portfolio = self.0.portfolio().clone();
        portfolio.available_cash += order.reserved_cash;
        portfolio.reserved_cash = subtract(portfolio.reserved_cash, order.reserved_cash);
        let mut position = PositionService::new(self.0).current(&order.request.symbol);
        if !order.request.side.is_entry() {
            let reserved: f64 = order.allocations.iter().map(|(_, units)| units).sum();
            position.reserved_quantity = subtract(position.reserved_quantity, reserved);
        }
        let lots = TradeService::new(self.0).release(&mut order);
        order.reserved_cash = 0.0;
        order.status = status;
        order.updated_at = timestamp;
        self.0.commit(portfolio, position, order, lots)
    }

    fn pending_at(&self, id: OrderId, timestamp: i64) -> Result<Order> {
        let order = self
            .get(id)
            .ok_or(BacktestError::InvalidInput("unknown order ID"))?;
        if !order.status.is_pending() || timestamp < order.updated_at {
            return Err(BacktestError::InvalidInput(
                "order is not pending or update precedes last change",
            ));
        }
        Ok(order.clone())
    }
}

fn opposes(side: OrderSide, amount: f64) -> bool {
    (side == OrderSide::Buy && amount < 0.0) || (side == OrderSide::Short && amount > 0.0)
}
