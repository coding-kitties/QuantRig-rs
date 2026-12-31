use crate::domain::models::{
    Bar, Execution, Order, OrderDetails, OrderId, OrderRequest, OrderSide, OrderStatus, OrderType,
    Portfolio, Position, Trade,
};
use crate::domain::repositories::{OrderQuery, RepositoryProvider};
use crate::domain::{BacktestError, Result};

use super::{
    PortfolioService, PortfolioSnapshotService, PositionService, TradeService, finite, near,
    positive, subtract,
};

/// Validates orders and coordinates reservations and settlement across one portfolio.
pub struct OrderService<'a> {
    repositories: &'a dyn RepositoryProvider,
    portfolio_id: u64,
    positions: PositionService<'a>,
    trades: TradeService<'a>,
    snapshots: Option<PortfolioSnapshotService<'a>>,
}

impl<'a> OrderService<'a> {
    pub(crate) fn new(repositories: &'a dyn RepositoryProvider, portfolio_id: u64) -> Self {
        Self {
            repositories,
            portfolio_id,
            positions: PositionService::new(repositories, portfolio_id),
            trades: TradeService::new(repositories, portfolio_id),
            snapshots: Some(PortfolioSnapshotService::new(repositories, portfolio_id)),
        }
    }

    /// Backtests capture marked snapshots at the run's configured interval.
    pub(crate) fn for_backtest(
        repositories: &'a dyn RepositoryProvider,
        portfolio_id: u64,
    ) -> Self {
        Self {
            snapshots: None,
            ..Self::new(repositories, portfolio_id)
        }
    }

    /// Never allow an order ID to bypass portfolio selection.
    pub fn get(&self, id: OrderId) -> Result<Order> {
        let order = self.repositories.orders().get(id)?;
        if order.portfolio_id != self.portfolio_id {
            return Err(BacktestError::InvalidInput("order not found in portfolio"));
        }
        Ok(order)
    }

    pub fn get_all(&self, mut query: OrderQuery) -> Result<Vec<Order>> {
        query.portfolio_id = Some(self.portfolio_id);
        self.repositories.orders().get_all(&query)
    }

    /// Returns all accepted orders in submission order.
    pub fn all(&self) -> Result<Vec<Order>> {
        let mut orders = self.get_all(OrderQuery::default())?;
        orders.sort_by_key(|order| order.id);
        Ok(orders)
    }

    /// Returns orders that can still receive fills, in submission order.
    pub fn pending(&self) -> Result<Vec<Order>> {
        let mut orders = self.get_all(OrderQuery {
            status: Some(OrderStatus::Open),
            ..Default::default()
        })?;
        orders.sort_by_key(|order| order.id);
        Ok(orders)
    }

    /// Accepts `request` and returns its ID after reserving cash or FIFO exit lots.
    ///
    /// Returns an error without accepting the order if the request is invalid,
    /// funds or units are unavailable, or it would open opposing positions.
    pub fn submit(&self, request: OrderRequest) -> Result<OrderId> {
        self.submit_with_details(request, OrderDetails::default())
    }

    /// Submits an order with optional strategy, exchange, trace and risk details.
    pub fn submit_with_details(
        &self,
        request: OrderRequest,
        details: OrderDetails,
    ) -> Result<OrderId> {
        let tx = self.repositories.begin()?;
        let id = self.submit_internal(request, details, false)?;
        tx.commit()?;
        Ok(id)
    }

    /// Applies one incremental `execution` to `id`, returning the updated order.
    ///
    /// Invalid or oversized fills, insufficient cash, or accounting overflow
    /// leave the order, positions, trades, and portfolio unchanged.
    pub fn fill(&self, id: OrderId, execution: Execution) -> Result<Order> {
        let tx = self.repositories.begin()?;
        let order = self.fill_internal(id, execution, false)?;
        tx.commit()?;
        Ok(order)
    }

    /// Cancels the unfilled remainder of `id` and releases its reservations.
    pub fn cancel(&self, id: OrderId, timestamp: i64) -> Result<()> {
        self.terminate(id, timestamp, OrderStatus::Canceled)
    }

    /// Expires the unfilled remainder of `id` and releases its reservations.
    pub fn expire(&self, id: OrderId, timestamp: i64) -> Result<()> {
        self.terminate(id, timestamp, OrderStatus::Expired)
    }

    /// Rejects the unfilled remainder of `id` and releases its reservations.
    pub fn reject(&self, id: OrderId, timestamp: i64) -> Result<()> {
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
    pub fn process_bar(&self, symbol: &str, bar: Bar) -> Result<Vec<OrderId>> {
        if !positive(bar.low)
            || !positive(bar.close)
            || !positive(bar.high)
            || bar.low > bar.close
            || bar.close > bar.high
        {
            return Err(BacktestError::InvalidInput("invalid execution bar prices"));
        }
        let ids: Vec<_> = self
            .pending()?
            .into_iter()
            .filter(|order| {
                order.request.symbol.eq_ignore_ascii_case(symbol)
                    && bar.timestamp >= order.updated_at
            })
            .map(|order| order.id)
            .collect();
        let mut filled = Vec::new();
        for id in ids {
            let tx = self.repositories.begin()?;
            let mut order = self.pending_at(id, bar.timestamp)?;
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
                        order.triggered_at = Some(bar.timestamp);
                        order.updated_at = bar.timestamp;
                        self.repositories.orders().update(id, order.clone())?;
                        None
                    }
                    _ => None,
                },
            };
            if let Some(price) = price {
                let quantity = order.remaining_quantity();
                self.fill_internal(
                    id,
                    Execution {
                        quantity,
                        price,
                        fee: 0.0,
                        timestamp: bar.timestamp,
                    },
                    false,
                )?;
                filled.push(id);
            }
            tx.commit()?;
        }
        Ok(filled)
    }

    pub(crate) fn execute_at_close(
        &self,
        symbol: &str,
        side: OrderSide,
        quantity: f64,
        bar: Bar,
        strategy_id: &str,
        fee: f64,
    ) -> Result<()> {
        let tx = self.repositories.begin()?;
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
            OrderDetails {
                strategy_id: Some(strategy_id.into()),
                ..Default::default()
            },
            allow_cover_deficit,
        )?;
        self.fill_internal(
            id,
            Execution {
                price: bar.close,
                quantity,
                fee,
                timestamp: bar.timestamp,
            },
            allow_cover_deficit,
        )?;
        tx.commit()
    }

    fn submit_internal(
        &self,
        mut request: OrderRequest,
        mut details: OrderDetails,
        allow_cover_deficit: bool,
    ) -> Result<OrderId> {
        request.symbol.make_ascii_uppercase();
        details.normalize();
        for (key, rules) in [
            ("pending_stop_losses", &mut details.pending_stop_losses),
            ("pending_take_profits", &mut details.pending_take_profits),
        ] {
            if let Some(value) = details.metadata.get(key).filter(|_| rules.is_empty()) {
                *rules = serde_json::from_value(value.clone())
                    .map_err(|_| BacktestError::InvalidInput("invalid pending risk rules"))?;
            }
        }
        let side = request.side;
        let price = request.order_type.reservation_price();
        if details.order_fee_rate.is_some_and(|v| !v.is_finite())
            || details.slippage.is_some_and(|v| !v.is_finite())
            || details
                .pending_stop_losses
                .iter()
                .chain(&details.pending_take_profits)
                .any(|rule| {
                    !side.is_entry()
                        || !positive(rule.percentage)
                        || !positive(rule.sell_percentage)
                        || rule.sell_percentage > 100.0
                })
        {
            return Err(BacktestError::InvalidInput("invalid order details"));
        }
        for (key, rules) in [
            ("pending_stop_losses", &details.pending_stop_losses),
            ("pending_take_profits", &details.pending_take_profits),
        ] {
            if !rules.is_empty() {
                let value = serde_json::to_value(rules)
                    .map_err(|_| BacktestError::InvalidInput("invalid pending risk rules"))?;
                details.metadata.insert(key.into(), value);
            }
        }
        if let OrderType::Market { estimated_price } = request.order_type {
            details
                .metadata
                .insert("estimated_price".into(), estimated_price.into());
        }
        let mut portfolio = self.repositories.portfolios().get(self.portfolio_id)?;
        if request.symbol.trim().is_empty()
            || request.symbol == portfolio.trading_symbol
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
        let mut position = self.positions.current(&request.symbol)?;
        if side.is_entry()
            && (opposes(side, position.amount)
                || self.pending()?.iter().any(|order| {
                    order.request.symbol == request.symbol
                        && order.request.side.is_entry()
                        && order.request.side != side
                }))
        {
            return Err(BacktestError::InvalidInput(
                "opposing entries require hedge mode",
            ));
        }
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
        let mut order = Order {
            position_id: position.id,
            portfolio_id: portfolio.id,
            details,
            status: OrderStatus::Open,
            reserved_cash,
            ..Order::new(request, &portfolio.trading_symbol)
        };
        let lots = if side.is_entry() {
            Vec::new()
        } else {
            let lots = self.trades.reserve(&mut order)?;
            position.reserved_quantity += order.request.quantity;
            lots
        };
        Ok(self.save(portfolio, position, order, lots)?.id)
    }

    fn fill_internal(
        &self,
        id: OrderId,
        mut execution: Execution,
        allow_cover_deficit: bool,
    ) -> Result<Order> {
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
        let mut settlement = self.trades.settle(&mut order, execution, notional)?;
        let mut position = self.positions.current(&order.request.symbol)?;
        PositionService::settle(
            &mut position,
            side,
            execution.quantity,
            settlement.cost_basis,
        )?;

        let mut portfolio = self.repositories.portfolios().get(self.portfolio_id)?;
        PortfolioService::settle(
            &mut portfolio,
            side,
            notional,
            execution.fee,
            release,
            settlement.realized_pnl,
            allow_cover_deficit,
        )?;
        order.reserved_cash = subtract(order.reserved_cash, release);
        order.filled_quantity = if complete {
            order.request.quantity
        } else {
            order.filled_quantity + execution.quantity
        };
        order.filled_value += notional;
        order.fees += execution.fee;
        order.order_fee_currency = Some(portfolio.trading_symbol.clone());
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
        for lot in &mut settlement.lots {
            lot.record_order(&order);
        }
        finite(&[
            portfolio.cash(),
            portfolio.available_cash,
            portfolio.realized_pnl,
            portfolio.fees,
            order.filled_value,
            order.fees,
        ])?;
        self.save(portfolio, position, order, settlement.lots)
    }

    fn terminate(&self, id: OrderId, timestamp: i64, status: OrderStatus) -> Result<()> {
        let tx = self.repositories.begin()?;
        let mut order = self.pending_at(id, timestamp)?;
        let mut portfolio = self.repositories.portfolios().get(self.portfolio_id)?;
        portfolio.available_cash += order.reserved_cash;
        portfolio.reserved_cash = subtract(portfolio.reserved_cash, order.reserved_cash);
        let mut position = self.positions.current(&order.request.symbol)?;
        if !order.request.side.is_entry() {
            let reserved: f64 = order.allocations.iter().map(|(_, units)| units).sum();
            position.reserved_quantity = subtract(position.reserved_quantity, reserved);
        }
        let mut lots = self.trades.release(&mut order)?;
        order.reserved_cash = 0.0;
        order.status = status;
        order.updated_at = timestamp;
        if order.request.side.is_entry() && order.filled_quantity > 0.0 {
            lots.extend(self.trades.get(id)?);
        }
        for lot in &mut lots {
            if lot.orders.iter().any(|snapshot| snapshot.id == id) {
                lot.record_order(&order);
            }
        }
        self.save(portfolio, position, order, lots)?;
        tx.commit()
    }

    fn pending_at(&self, id: OrderId, timestamp: i64) -> Result<Order> {
        let order = self.get(id)?;
        if !order.status.is_pending() || timestamp < order.updated_at {
            return Err(BacktestError::InvalidInput(
                "order is not pending or update precedes last change",
            ));
        }
        Ok(order)
    }

    /// The caller holds the transaction from the first balance read through capture.
    fn save(
        &self,
        mut portfolio: Portfolio,
        position: Position,
        order: Order,
        lots: Vec<Trade>,
    ) -> Result<Order> {
        let previous = self.repositories.positions().get(order.position_id)?;
        if previous.id != position.id || previous.portfolio_id != portfolio.id {
            return Err(BacktestError::InvalidInput(
                "order position does not belong to portfolio",
            ));
        }
        portfolio.created_at.get_or_insert(order.request.created_at);
        portfolio.updated_at = Some(order.updated_at);
        portfolio.allocated += position.net_cost() - previous.net_cost();
        self.positions
            .sync_quote(&portfolio.trading_symbol, portfolio.available_cash)?;
        self.repositories
            .positions()
            .update(position.id, position)?;
        let portfolio = self
            .repositories
            .portfolios()
            .update(portfolio.id, portfolio)?;
        let orders = self.repositories.orders();
        let order = if order.id == 0 {
            orders.create(order)?
        } else {
            orders.update(order.id, order)?
        };
        for trade in lots {
            self.trades.save(trade)?;
        }
        if let Some(snapshots) = &self.snapshots {
            snapshots.record(
                &portfolio,
                order.updated_at,
                portfolio.cash() + portfolio.allocated,
            )?;
        }
        Ok(order)
    }
}

fn opposes(side: OrderSide, amount: f64) -> bool {
    (side == OrderSide::Buy && amount < 0.0) || (side == OrderSide::Short && amount > 0.0)
}
