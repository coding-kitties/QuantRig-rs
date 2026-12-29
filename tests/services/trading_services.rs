use quantrig_rs::app::{
    AppConfig, AppContainer, Bar, Execution, OrderRequest, OrderSide, OrderStatus, OrderType,
    Portfolio, TradeSide, TradeStatus, TradingStorage,
};

fn funded_container() -> (AppContainer, u64) {
    let container = AppContainer::from_config(AppConfig {
        trading_storage: TradingStorage::InMemory,
        ..AppConfig::default()
    });
    let portfolio = container
        .portfolio_service()
        .unwrap()
        .create(Portfolio::new("main", "EUR", 1_000.0, "TEST").unwrap())
        .unwrap();
    (container, portfolio.id)
}

fn limit(symbol: &str, side: OrderSide, quantity: f64, price: f64) -> OrderRequest {
    OrderRequest {
        symbol: symbol.into(),
        side,
        order_type: OrderType::Limit { price },
        quantity,
        created_at: 1,
    }
}

fn execution(quantity: f64, price: f64, fee: f64, timestamp: i64) -> Execution {
    Execution {
        quantity,
        price,
        fee,
        timestamp,
    }
}

#[test]
fn orders_positions_trades_and_snapshots_are_isolated_by_portfolio() {
    let (container, main) = funded_container();
    let portfolios = container.portfolio_service().unwrap();
    let other = portfolios
        .create(Portfolio::new("other", "EUR", 500.0, "TEST").unwrap())
        .unwrap()
        .id;
    let first = container.order_service(main).unwrap();
    let second = container.order_service(other).unwrap();
    let buy = first
        .submit(limit("ADA", OrderSide::Buy, 1.0, 100.0))
        .unwrap();
    assert!(second.all().unwrap().is_empty());
    let another = second
        .submit(limit("ADA", OrderSide::Buy, 2.0, 80.0))
        .unwrap();
    assert_ne!(buy, another);
    assert!(second.fill(buy, execution(1.0, 80.0, 0.0, 2)).is_err());
    assert_eq!(first.get(buy).unwrap().filled_quantity, 0.0);
    first.fill(buy, execution(1.0, 100.0, 0.0, 2)).unwrap();
    second.fill(another, execution(2.0, 80.0, 0.0, 2)).unwrap();
    for (id, order, quantity, cash) in [(main, buy, 1.0, 900.0), (other, another, 2.0, 340.0)] {
        assert_eq!(portfolios.get(id).unwrap().available_cash, cash);
        assert_eq!(
            container
                .position_service(id)
                .unwrap()
                .get("ADA")
                .unwrap()
                .unwrap()
                .amount,
            quantity
        );
        let trades = container.trade_service(id).unwrap();
        assert_eq!(trades.all().unwrap(), [trades.get(order).unwrap().unwrap()]);
        let snapshots = container
            .portfolio_snapshot_service(id)
            .unwrap()
            .all()
            .unwrap();
        assert_eq!(snapshots.len(), 2);
        assert!(snapshots.iter().all(|snapshot| snapshot.portfolio_id == id));
        let holdings = container
            .position_snapshot_service(id)
            .unwrap()
            .for_symbol("ADA")
            .unwrap();
        assert_eq!(holdings.len(), 2);
        assert!(
            holdings
                .iter()
                .all(|holding| holding.position.portfolio_id == id)
        );
    }
}

// Adapted behavior from the Python framework's test_order_service.py,
// test_order_service_short_phase2.py, test_position_service.py,
// test_trade_service.py, and test_order_backtest_service.py.

#[test]
fn pending_buy_reserves_cash_and_cancel_returns_only_unspent_cash() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let positions = container.position_service(portfolio_id).unwrap();
    let trades = container.trade_service(portfolio_id).unwrap();
    let portfolio = || {
        container
            .portfolio_service()
            .unwrap()
            .get(portfolio_id)
            .unwrap()
    };
    let order = orders
        .submit(limit("ADA", OrderSide::Buy, 2.0, 100.0))
        .unwrap();
    assert_eq!(portfolio().available_cash, 800.0);
    assert_eq!(positions.get("EUR").unwrap().unwrap().amount, 800.0);
    assert_eq!(positions.get("ADA").unwrap().unwrap().amount, 0.0);
    assert!(trades.get(order).unwrap().is_none());

    orders.fill(order, execution(1.0, 90.0, 2.0, 2)).unwrap();
    assert_eq!(portfolio().available_cash, 808.0);
    assert_eq!(portfolio().reserved_cash, 100.0);
    let position = positions.get("ADA").unwrap().unwrap();
    assert_eq!((position.amount, position.cost), (1.0, 90.0));
    assert_eq!(trades.get(order).unwrap().unwrap().opened_quantity, 1.0);
    orders.cancel(order, 3).unwrap();
    assert_eq!(portfolio().available_cash, 908.0);
    assert_eq!(portfolio().reserved_cash, 0.0);
    assert_eq!(orders.pending().unwrap().len(), 0);
    assert_eq!(orders.get(order).unwrap().status, OrderStatus::Canceled);
    assert!(orders.fill(order, execution(1.0, 90.0, 0.0, 4)).is_err());
}

#[test]
fn sell_realizes_only_filled_quantity_and_cancel_releases_lots() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let positions = container.position_service(portfolio_id).unwrap();
    let trades = container.trade_service(portfolio_id).unwrap();
    let portfolio = || {
        container
            .portfolio_service()
            .unwrap()
            .get(portfolio_id)
            .unwrap()
    };
    let buy = orders
        .submit(limit("ADA", OrderSide::Buy, 2.0, 100.0))
        .unwrap();
    orders.fill(buy, execution(2.0, 100.0, 2.0, 2)).unwrap();
    let sell = orders
        .submit(limit("ADA", OrderSide::Sell, 2.0, 120.0))
        .unwrap();
    let trade = trades.get(buy).unwrap().unwrap();
    assert_eq!(trade.status(), TradeStatus::Open);
    assert_eq!(trade.available_quantity(), 0.0);
    assert_eq!(trade.realized_pnl, 0.0);
    assert_eq!(positions.get("ADA").unwrap().unwrap().cost, 200.0);

    orders.fill(sell, execution(1.0, 130.0, 1.0, 3)).unwrap();
    assert_eq!(trades.get(buy).unwrap().unwrap().realized_pnl, 28.0);
    assert_eq!(
        trades.get(buy).unwrap().unwrap().status(),
        TradeStatus::Open
    );
    assert_eq!(portfolio().available_cash, 927.0);
    assert_eq!(positions.get("ADA").unwrap().unwrap().cost, 100.0);
    orders.cancel(sell, 4).unwrap();
    assert_eq!(trades.get(buy).unwrap().unwrap().available_quantity(), 1.0);

    let final_sell = orders
        .submit(limit("ADA", OrderSide::Sell, 1.0, 140.0))
        .unwrap();
    orders
        .fill(final_sell, execution(1.0, 140.0, 1.0, 5))
        .unwrap();
    let trade = trades.get(buy).unwrap().unwrap();
    assert_eq!(trade.status(), TradeStatus::Closed);
    assert_eq!(trade.closed_at, Some(5));
    assert_eq!(trade.realized_pnl, 66.0);
    assert_eq!(portfolio().realized_pnl, 66.0);
    assert_eq!(portfolio().available_cash, 1_066.0);
    assert_eq!(positions.get("ADA").unwrap().unwrap().cost, 0.0);
}

#[test]
fn short_collateral_fifo_covers_and_fees_match_the_reference() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let positions = container.position_service(portfolio_id).unwrap();
    let trades = container.trade_service(portfolio_id).unwrap();
    let portfolio = || {
        container
            .portfolio_service()
            .unwrap()
            .get(portfolio_id)
            .unwrap()
    };
    for (i, price) in [100.0, 120.0].into_iter().enumerate() {
        let cash = portfolio().available_cash;
        let order = orders
            .submit(limit("ADA", OrderSide::Short, 1.0, price))
            .unwrap();
        assert_eq!(portfolio().available_cash, cash - price);
        orders
            .fill(order, execution(1.0, price, 2.0, i as i64 + 2))
            .unwrap();
        assert_eq!(portfolio().available_cash, cash + price - 2.0);
        assert_eq!(trades.get(order).unwrap().unwrap().side, TradeSide::Short);
    }
    assert_eq!(positions.get("ADA").unwrap().unwrap().amount, -2.0);
    let cover = orders
        .submit(limit("ADA", OrderSide::Cover, 1.0, 80.0))
        .unwrap();
    assert_eq!(portfolio().available_cash, 1_136.0);
    orders.fill(cover, execution(1.0, 80.0, 1.0, 4)).unwrap();
    assert_eq!(positions.get("ADA").unwrap().unwrap().cost, 120.0);
    assert_eq!(portfolio().available_cash, 1_135.0);
    assert_eq!(portfolio().realized_pnl, 17.0);
    let cover = orders
        .submit(limit("ADA", OrderSide::Cover, 1.0, 90.0))
        .unwrap();
    orders.fill(cover, execution(1.0, 90.0, 1.0, 5)).unwrap();
    assert_eq!(positions.get("ADA").unwrap().unwrap().amount, 0.0);
    assert_eq!(portfolio().available_cash, 1_044.0);
    assert_eq!(portfolio().realized_pnl, 44.0);
    assert!(
        trades
            .all()
            .unwrap()
            .iter()
            .all(|trade| trade.status() == TradeStatus::Closed)
    );
}

#[test]
fn partial_cover_cancel_preserves_the_short_and_refunds_the_remainder() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let positions = container.position_service(portfolio_id).unwrap();
    let trades = container.trade_service(portfolio_id).unwrap();
    let portfolio = || {
        container
            .portfolio_service()
            .unwrap()
            .get(portfolio_id)
            .unwrap()
    };
    let rejected = orders
        .submit(limit("ADA", OrderSide::Short, 10.0, 10.0))
        .unwrap();
    assert_eq!(portfolio().available_cash, 900.0);
    orders.reject(rejected, 2).unwrap();
    assert_eq!(portfolio().available_cash, 1_000.0);
    assert!(trades.get(rejected).unwrap().is_none());

    let short = orders
        .submit(limit("ADA", OrderSide::Short, 10.0, 10.0))
        .unwrap();
    orders.fill(short, execution(10.0, 10.0, 0.0, 2)).unwrap();
    let cover = orders
        .submit(limit("ADA", OrderSide::Cover, 10.0, 8.0))
        .unwrap();
    assert_eq!(portfolio().available_cash, 1_020.0);
    orders.fill(cover, execution(4.0, 8.0, 0.0, 3)).unwrap();
    orders.cancel(cover, 4).unwrap();
    let lot = trades.get(short).unwrap().unwrap();
    assert_eq!(lot.status(), TradeStatus::Open);
    assert_eq!(lot.available_quantity(), 6.0);
    assert_eq!(lot.realized_pnl, 8.0);
    assert_eq!(positions.get("ADA").unwrap().unwrap().amount, -6.0);
    assert_eq!(portfolio().available_cash, 1_068.0);
}

#[test]
fn successive_entry_fills_extend_the_same_lot_after_a_partial_exit() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let positions = container.position_service(portfolio_id).unwrap();
    let trades = container.trade_service(portfolio_id).unwrap();
    let portfolio = || {
        container
            .portfolio_service()
            .unwrap()
            .get(portfolio_id)
            .unwrap()
    };
    let buy = orders
        .submit(limit("ADA", OrderSide::Buy, 3.0, 100.0))
        .unwrap();
    orders.fill(buy, execution(2.0, 100.0, 2.0, 2)).unwrap();
    let sell = orders
        .submit(limit("ADA", OrderSide::Sell, 1.0, 110.0))
        .unwrap();
    orders.fill(sell, execution(1.0, 110.0, 0.0, 3)).unwrap();
    orders.fill(buy, execution(1.0, 80.0, 1.0, 4)).unwrap();

    assert_eq!(trades.all().unwrap().len(), 1);
    let lot = trades.get(buy).unwrap().unwrap();
    assert_eq!((lot.opened_quantity, lot.remaining_quantity), (3.0, 2.0));
    assert_eq!(lot.remaining_cost, 180.0);
    assert_eq!(lot.realized_pnl, 9.0);
    let position = positions.get("ADA").unwrap().unwrap();
    assert_eq!((position.amount, position.cost), (2.0, 180.0));
    assert_eq!(portfolio().fees, 3.0);
}

#[test]
fn trailing_stop_tracks_marks_and_reports_only_available_lots() {
    let (container, id) = funded_container();
    let orders = container.order_service(id).unwrap();
    let trades = container.trade_service(id).unwrap();
    let buy = orders
        .submit(limit("BTC", OrderSide::Buy, 1.0, 100.0))
        .unwrap();
    orders.fill(buy, execution(1.0, 100.0, 1.0, 2)).unwrap();
    trades
        .add_stop_loss(
            buy,
            quantrig_rs::app::RiskRule {
                percentage: 10.0,
                trailing: true,
                sell_percentage: 100.0,
                mirror_on_exchange: false,
            },
        )
        .unwrap();
    trades
        .update_trades_with_market_data("BTC", 120.0, 3)
        .unwrap();
    assert!(trades.triggered_trades("BTC").unwrap().is_empty());
    trades
        .update_trades_with_market_data("BTC", 107.0, 4)
        .unwrap();
    assert_eq!(
        trades.triggered_trades("BTC").unwrap()[0].opening_order_id,
        buy
    );
    let mut sell = limit("BTC", OrderSide::Sell, 1.0, 107.0);
    sell.created_at = 5;
    orders.submit(sell).unwrap();
    assert!(trades.triggered_trades("BTC").unwrap().is_empty());
}

#[test]
fn invalid_reservations_and_executions_are_atomic() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let positions = container.position_service(portfolio_id).unwrap();
    let trades = container.trade_service(portfolio_id).unwrap();
    let portfolio = || {
        container
            .portfolio_service()
            .unwrap()
            .get(portfolio_id)
            .unwrap()
    };
    let request = OrderRequest {
        symbol: "ADA".into(),
        side: OrderSide::Buy,
        order_type: OrderType::Market {
            estimated_price: 100.0,
        },
        quantity: 11.0,
        created_at: 1,
    };
    assert!(orders.submit(request).is_err());
    assert_eq!(orders.all().unwrap().len(), 0);
    assert!(positions.get("ADA").unwrap().is_none());
    assert_eq!(portfolio().available_cash, 1_000.0);

    let buy = orders
        .submit(limit("ADA", OrderSide::Buy, 1.0, 100.0))
        .unwrap();
    // The failed reservation must also roll back the asset's ID allocation.
    assert_eq!(orders.get(buy).unwrap().position_id, 2);
    for invalid in [
        execution(1.0, 100.0, f64::NAN, 2),
        execution(1.0, 100.0, -1.0, 2),
        execution(1.0, 100.0, 901.0, 2),
        execution(1.01, 100.0, 0.0, 2),
        execution(1.0, 101.0, 0.0, 2),
        execution(1.0, 100.0, 0.0, 0),
    ] {
        assert!(orders.fill(buy, invalid).is_err());
        assert_eq!(orders.get(buy).unwrap().filled_quantity, 0.0);
        assert_eq!(portfolio().available_cash, 900.0);
        assert_eq!(portfolio().reserved_cash, 100.0);
        assert_eq!(positions.get("ADA").unwrap().unwrap().amount, 0.0);
        assert_eq!(trades.all().unwrap().len(), 0);
    }
    orders.expire(buy, 3).unwrap();
    assert_eq!(portfolio().available_cash, 1_000.0);
    assert_eq!(orders.get(buy).unwrap().status, OrderStatus::Expired);
}

#[test]
fn competing_exits_keep_their_lots_and_releasing_one_does_not_unreserve_another() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let positions = container.position_service(portfolio_id).unwrap();
    let trades = container.trade_service(portfolio_id).unwrap();
    let first = orders
        .submit(limit("ADA", OrderSide::Buy, 1.0, 100.0))
        .unwrap();
    let second = orders
        .submit(limit("ADA", OrderSide::Buy, 1.0, 120.0))
        .unwrap();
    orders.fill(first, execution(1.0, 100.0, 0.0, 2)).unwrap();
    orders.fill(second, execution(1.0, 120.0, 0.0, 3)).unwrap();
    let first_exit = orders
        .submit(limit("ADA", OrderSide::Sell, 1.0, 130.0))
        .unwrap();
    let second_exit = orders
        .submit(limit("ADA", OrderSide::Sell, 1.0, 130.0))
        .unwrap();
    let extra_exit = orders.submit(OrderRequest {
        symbol: "ADA".into(),
        side: OrderSide::Sell,
        order_type: OrderType::Limit { price: 130.0 },
        quantity: 0.1,
        created_at: 3,
    });
    assert!(extra_exit.is_err());
    orders
        .fill(second_exit, execution(1.0, 130.0, 0.0, 4))
        .unwrap();
    assert_eq!(
        trades.get(first).unwrap().unwrap().available_quantity(),
        0.0
    );
    assert_eq!(trades.get(second).unwrap().unwrap().realized_pnl, 10.0);
    orders.reject(first_exit, 5).unwrap();
    assert_eq!(
        positions.get("ADA").unwrap().unwrap().available_quantity(),
        1.0
    );
    assert_eq!(
        trades.get(first).unwrap().unwrap().available_quantity(),
        1.0
    );
    assert_eq!(positions.get("ADA").unwrap().unwrap().cost, 100.0);
}

#[test]
fn full_fractional_exit_handles_fifo_roundoff() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let positions = container.position_service(portfolio_id).unwrap();
    let trades = container.trade_service(portfolio_id).unwrap();
    let portfolio = || {
        container
            .portfolio_service()
            .unwrap()
            .get(portfolio_id)
            .unwrap()
    };
    for (i, quantity) in [0.1, 0.2, 0.3].into_iter().enumerate() {
        let buy = orders
            .submit(limit("ADA", OrderSide::Buy, quantity, 100.0))
            .unwrap();
        orders
            .fill(buy, execution(quantity, 100.0, 0.0, i as i64 + 2))
            .unwrap();
    }
    let quantity = positions.get("ADA").unwrap().unwrap().amount;
    let sell = orders
        .submit(limit("ADA", OrderSide::Sell, quantity, 110.0))
        .unwrap();
    orders
        .fill(sell, execution(quantity, 110.0, 0.0, 5))
        .unwrap();
    assert_eq!(positions.get("ADA").unwrap().unwrap().amount, 0.0);
    assert!(
        trades
            .all()
            .unwrap()
            .iter()
            .all(|trade| trade.status() == TradeStatus::Closed)
    );
    assert!((portfolio().realized_pnl - 6.0).abs() < 1e-12);
}

#[test]
fn pending_limit_fills_when_touched_and_stop_limit_needs_a_later_bar() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let order = orders
        .submit(limit("ADA", OrderSide::Buy, 1.0, 100.0))
        .unwrap();
    {
        assert!(
            orders
                .process_bar("ADA", Bar::from_close(0, 99.0))
                .unwrap()
                .is_empty()
        );
        assert!(
            orders
                .process_bar("ADA", Bar::from_close(2, 101.0))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            orders
                .process_bar("ADA", Bar::from_close(3, 100.0))
                .unwrap(),
            [order]
        );
    }

    let stop = orders
        .submit(OrderRequest {
            symbol: "ADA".into(),
            side: OrderSide::Buy,
            order_type: OrderType::StopLimit {
                stop_price: 110.0,
                limit_price: 112.0,
            },
            quantity: 1.0,
            created_at: 4,
        })
        .unwrap();
    let trigger_bar = Bar {
        timestamp: 4,
        high: 113.0,
        low: 107.0,
        close: 111.0,
    };
    assert!(orders.process_bar("ADA", trigger_bar).unwrap().is_empty());
    assert_eq!(orders.get(stop).unwrap().triggered_at, Some(4));
    assert!(orders.process_bar("ADA", trigger_bar).unwrap().is_empty());
    assert_eq!(
        orders
            .process_bar("ADA", Bar::from_close(5, 111.0))
            .unwrap(),
        [stop]
    );
}

#[test]
fn market_order_settles_at_the_bar_close_not_the_reservation_price() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let positions = container.position_service(portfolio_id).unwrap();
    let portfolio = || {
        container
            .portfolio_service()
            .unwrap()
            .get(portfolio_id)
            .unwrap()
    };
    let id = orders
        .submit(OrderRequest {
            symbol: "ADA".into(),
            side: OrderSide::Buy,
            order_type: OrderType::Market {
                estimated_price: 100.0,
            },
            quantity: 2.0,
            created_at: 1,
        })
        .unwrap();
    assert_eq!(portfolio().reserved_cash, 200.0);

    let bar = Bar::from_close(2, 110.0);
    assert!(orders.process_bar("DOT", bar).unwrap().is_empty());
    assert_eq!(orders.process_bar("ADA", bar).unwrap(), [id]);
    assert_eq!(orders.get(id).unwrap().filled_value, 220.0);
    assert_eq!(portfolio().available_cash, 780.0);
    assert_eq!(portfolio().reserved_cash, 0.0);
    assert_eq!(positions.get("ADA").unwrap().unwrap().cost, 220.0);
}

#[test]
fn cover_requires_sufficient_short_units_without_reserving_cash_on_failure() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let positions = container.position_service(portfolio_id).unwrap();
    let trades = container.trade_service(portfolio_id).unwrap();
    let portfolio = || {
        container
            .portfolio_service()
            .unwrap()
            .get(portfolio_id)
            .unwrap()
    };
    let cover = |quantity| OrderRequest {
        symbol: "ADA".into(),
        side: OrderSide::Cover,
        order_type: OrderType::Limit { price: 80.0 },
        quantity,
        created_at: 3,
    };
    assert!(orders.submit(cover(1.0)).is_err());
    assert_eq!(portfolio().reserved_cash, 0.0);
    assert!(positions.get("ADA").unwrap().is_none());

    let short = orders
        .submit(limit("ADA", OrderSide::Short, 1.0, 100.0))
        .unwrap();
    orders.fill(short, execution(1.0, 100.0, 0.0, 2)).unwrap();
    let before = portfolio();
    assert!(orders.submit(cover(1.5)).is_err());
    assert_eq!(portfolio(), before);
    assert_eq!(orders.pending().unwrap().len(), 0);
    let position = positions.get("ADA").unwrap().unwrap();
    assert_eq!(position.amount, -1.0);
    assert_eq!(position.available_quantity(), 1.0);
    assert_eq!(
        trades.get(short).unwrap().unwrap().available_quantity(),
        1.0
    );
}

#[test]
fn unrelated_pending_exit_does_not_delay_trade_close() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let positions = container.position_service(portfolio_id).unwrap();
    let trades = container.trade_service(portfolio_id).unwrap();
    let portfolio = || {
        container
            .portfolio_service()
            .unwrap()
            .get(portfolio_id)
            .unwrap()
    };
    let ada_buy = orders
        .submit(limit("ADA", OrderSide::Buy, 1.0, 100.0))
        .unwrap();
    let dot_buy = orders
        .submit(limit("DOT", OrderSide::Buy, 1.0, 100.0))
        .unwrap();
    orders.fill(ada_buy, execution(1.0, 100.0, 0.0, 2)).unwrap();
    orders.fill(dot_buy, execution(1.0, 100.0, 0.0, 2)).unwrap();
    let ada_sell = orders
        .submit(limit("ADA", OrderSide::Sell, 1.0, 120.0))
        .unwrap();
    let dot_sell = orders
        .submit(limit("DOT", OrderSide::Sell, 1.0, 120.0))
        .unwrap();
    orders
        .fill(ada_sell, execution(1.0, 120.0, 0.0, 3))
        .unwrap();

    assert_eq!(
        trades.get(ada_buy).unwrap().unwrap().status(),
        TradeStatus::Closed
    );
    let dot = trades.get(dot_buy).unwrap().unwrap();
    assert_eq!(dot.status(), TradeStatus::Open);
    assert_eq!(dot.available_quantity(), 0.0);
    assert!(orders.get(dot_sell).unwrap().status.is_pending());
    assert_eq!(positions.get("DOT").unwrap().unwrap().cost, 100.0);
    assert_eq!(portfolio().realized_pnl, 20.0);
}
