use quantrig_rs::app::{
    App, AppConfig, Bar, Execution, OrderId, OrderRequest, OrderSide, OrderStatus, OrderType,
    TradeSide, TradeStatus, TradingSession, TradingStorage, create_app,
};

fn in_memory_app() -> App {
    create_app(AppConfig {
        trading_storage: TradingStorage::InMemory,
        ..AppConfig::default()
    })
}

fn limit(
    session: &mut TradingSession,
    symbol: &str,
    side: OrderSide,
    quantity: f64,
    price: f64,
) -> OrderId {
    session
        .orders()
        .submit(OrderRequest {
            symbol: symbol.into(),
            side,
            order_type: OrderType::Limit { price },
            quantity,
            created_at: 1,
        })
        .unwrap()
}

fn execution(quantity: f64, price: f64, fee: f64, timestamp: i64) -> Execution {
    Execution {
        quantity,
        price,
        fee,
        timestamp,
    }
}

fn settle(session: &mut TradingSession, order: OrderId, fill: Execution) {
    session.orders().fill(order, fill).unwrap();
}

// Adapted behavior from the Python framework's test_order_service.py,
// test_order_service_short_phase2.py, test_position_service.py,
// test_trade_service.py, and test_order_backtest_service.py.

#[test]
fn pending_buy_reserves_cash_and_cancel_returns_only_unspent_cash() {
    let app = in_memory_app();
    let mut session = app.trading_session("EUR", 1_000.0).unwrap();
    let order = limit(&mut session, "ADA", OrderSide::Buy, 2.0, 100.0);
    assert_eq!(session.portfolio().available_cash, 800.0);
    assert_eq!(session.positions().get("EUR").unwrap().amount, 800.0);
    assert_eq!(session.positions().get("ADA").unwrap().amount, 0.0);
    assert!(session.trades().get(order).is_none());

    settle(&mut session, order, execution(1.0, 90.0, 2.0, 2));
    assert_eq!(session.portfolio().available_cash, 808.0);
    assert_eq!(session.portfolio().reserved_cash, 100.0);
    let position = session.positions().get("ADA").unwrap();
    assert_eq!((position.amount, position.cost), (1.0, 90.0));
    assert_eq!(session.trades().get(order).unwrap().opened_quantity, 1.0);
    session.orders().cancel(order, 3).unwrap();
    assert_eq!(session.portfolio().available_cash, 908.0);
    assert_eq!(session.portfolio().reserved_cash, 0.0);
    let mut orders = session.orders();
    assert_eq!(orders.pending().count(), 0);
    assert_eq!(orders.get(order).unwrap().status, OrderStatus::Canceled);
    assert!(orders.fill(order, execution(1.0, 90.0, 0.0, 4)).is_err());
    assert!(
        app.trading_session("EUR", 1_000.0)
            .unwrap()
            .orders()
            .all()
            .next()
            .is_none()
    );
}

#[test]
fn sell_realizes_only_filled_quantity_and_cancel_releases_lots() {
    let mut session = TradingSession::new("EUR", 1_000.0).unwrap();
    let buy = limit(&mut session, "ADA", OrderSide::Buy, 2.0, 100.0);
    settle(&mut session, buy, execution(2.0, 100.0, 2.0, 2));
    let sell = limit(&mut session, "ADA", OrderSide::Sell, 2.0, 120.0);
    let trade = session.trades().get(buy).unwrap();
    assert_eq!(trade.status(), TradeStatus::Open);
    assert_eq!(trade.available_quantity(), 0.0);
    assert_eq!(trade.realized_pnl, 0.0);
    assert_eq!(session.positions().get("ADA").unwrap().cost, 200.0);

    settle(&mut session, sell, execution(1.0, 130.0, 1.0, 3));
    assert_eq!(session.trades().get(buy).unwrap().realized_pnl, 28.0);
    assert_eq!(
        session.trades().get(buy).unwrap().status(),
        TradeStatus::Open
    );
    assert_eq!(session.portfolio().available_cash, 927.0);
    assert_eq!(session.positions().get("ADA").unwrap().cost, 100.0);
    session.orders().cancel(sell, 4).unwrap();
    assert_eq!(session.trades().get(buy).unwrap().available_quantity(), 1.0);

    let final_sell = limit(&mut session, "ADA", OrderSide::Sell, 1.0, 140.0);
    settle(&mut session, final_sell, execution(1.0, 140.0, 1.0, 5));
    let trade = session.trades().get(buy).unwrap();
    assert_eq!(trade.status(), TradeStatus::Closed);
    assert_eq!(trade.closed_at, Some(5));
    assert_eq!(trade.realized_pnl, 66.0);
    assert_eq!(session.portfolio().realized_pnl, 66.0);
    assert_eq!(session.portfolio().available_cash, 1_066.0);
    assert_eq!(session.positions().get("ADA").unwrap().cost, 0.0);
}

#[test]
fn short_collateral_fifo_covers_and_fees_match_the_reference() {
    let mut session = TradingSession::new("EUR", 1_000.0).unwrap();
    for (i, price) in [100.0, 120.0].into_iter().enumerate() {
        let cash = session.portfolio().available_cash;
        let order = limit(&mut session, "ADA", OrderSide::Short, 1.0, price);
        assert_eq!(session.portfolio().available_cash, cash - price);
        settle(
            &mut session,
            order,
            execution(1.0, price, 2.0, i as i64 + 2),
        );
        assert_eq!(session.portfolio().available_cash, cash + price - 2.0);
        assert_eq!(session.trades().get(order).unwrap().side, TradeSide::Short);
    }
    assert_eq!(session.positions().get("ADA").unwrap().amount, -2.0);
    let cover = limit(&mut session, "ADA", OrderSide::Cover, 1.0, 80.0);
    assert_eq!(session.portfolio().available_cash, 1_136.0);
    settle(&mut session, cover, execution(1.0, 80.0, 1.0, 4));
    assert_eq!(session.positions().get("ADA").unwrap().cost, 120.0);
    assert_eq!(session.portfolio().available_cash, 1_135.0);
    assert_eq!(session.portfolio().realized_pnl, 17.0);
    let cover = limit(&mut session, "ADA", OrderSide::Cover, 1.0, 90.0);
    settle(&mut session, cover, execution(1.0, 90.0, 1.0, 5));
    assert_eq!(session.positions().get("ADA").unwrap().amount, 0.0);
    assert_eq!(session.portfolio().available_cash, 1_044.0);
    assert_eq!(session.portfolio().realized_pnl, 44.0);
    assert!(
        session
            .trades()
            .all()
            .all(|trade| trade.status() == TradeStatus::Closed)
    );
}

#[test]
fn partial_cover_cancel_preserves_the_short_and_refunds_the_remainder() {
    let mut session = TradingSession::new("EUR", 1_000.0).unwrap();
    let rejected = limit(&mut session, "ADA", OrderSide::Short, 10.0, 10.0);
    assert_eq!(session.portfolio().available_cash, 900.0);
    session.orders().reject(rejected, 2).unwrap();
    assert_eq!(session.portfolio().available_cash, 1_000.0);
    assert!(session.trades().get(rejected).is_none());

    let short = limit(&mut session, "ADA", OrderSide::Short, 10.0, 10.0);
    settle(&mut session, short, execution(10.0, 10.0, 0.0, 2));
    let cover = limit(&mut session, "ADA", OrderSide::Cover, 10.0, 8.0);
    assert_eq!(session.portfolio().available_cash, 1_020.0);
    settle(&mut session, cover, execution(4.0, 8.0, 0.0, 3));
    session.orders().cancel(cover, 4).unwrap();
    let lot = session.trades().get(short).unwrap();
    assert_eq!(lot.status(), TradeStatus::Open);
    assert_eq!(lot.available_quantity(), 6.0);
    assert_eq!(lot.realized_pnl, 8.0);
    assert_eq!(session.positions().get("ADA").unwrap().amount, -6.0);
    assert_eq!(session.portfolio().available_cash, 1_068.0);
}

#[test]
fn successive_entry_fills_extend_the_same_lot_after_a_partial_exit() {
    let mut session = TradingSession::new("EUR", 1_000.0).unwrap();
    let buy = limit(&mut session, "ADA", OrderSide::Buy, 3.0, 100.0);
    settle(&mut session, buy, execution(2.0, 100.0, 2.0, 2));
    let sell = limit(&mut session, "ADA", OrderSide::Sell, 1.0, 110.0);
    settle(&mut session, sell, execution(1.0, 110.0, 0.0, 3));
    settle(&mut session, buy, execution(1.0, 80.0, 1.0, 4));

    assert_eq!(session.trades().all().count(), 1);
    let lot = session.trades().get(buy).unwrap();
    assert_eq!((lot.opened_quantity, lot.remaining_quantity), (3.0, 2.0));
    assert_eq!(lot.remaining_cost, 180.0);
    assert_eq!(lot.realized_pnl, 9.0);
    let position = session.positions().get("ADA").unwrap();
    assert_eq!((position.amount, position.cost), (2.0, 180.0));
    assert_eq!(session.portfolio().fees, 3.0);
}

#[test]
fn invalid_reservations_and_executions_are_atomic() {
    let mut session = TradingSession::new("EUR", 1_000.0).unwrap();
    let request = OrderRequest {
        symbol: "ADA".into(),
        side: OrderSide::Buy,
        order_type: OrderType::Market {
            estimated_price: 100.0,
        },
        quantity: 11.0,
        created_at: 1,
    };
    assert!(session.orders().submit(request).is_err());
    assert_eq!(session.orders().all().count(), 0);
    assert!(session.positions().get("ADA").is_none());
    assert_eq!(session.portfolio().available_cash, 1_000.0);

    let buy = limit(&mut session, "ADA", OrderSide::Buy, 1.0, 100.0);
    for invalid in [
        execution(1.0, 100.0, f64::NAN, 2),
        execution(1.0, 100.0, -1.0, 2),
        execution(1.0, 100.0, 901.0, 2),
        execution(1.01, 100.0, 0.0, 2),
        execution(1.0, 101.0, 0.0, 2),
        execution(1.0, 100.0, 0.0, 0),
    ] {
        assert!(session.orders().fill(buy, invalid).is_err());
        assert_eq!(session.orders().get(buy).unwrap().filled_quantity, 0.0);
        assert_eq!(session.portfolio().available_cash, 900.0);
        assert_eq!(session.portfolio().reserved_cash, 100.0);
        assert_eq!(session.positions().get("ADA").unwrap().amount, 0.0);
        assert_eq!(session.trades().all().count(), 0);
    }
    session.orders().expire(buy, 3).unwrap();
    assert_eq!(session.portfolio().available_cash, 1_000.0);
    assert_eq!(
        session.orders().get(buy).unwrap().status,
        OrderStatus::Expired
    );
}

#[test]
fn competing_exits_keep_their_lots_and_releasing_one_does_not_unreserve_another() {
    let mut session = TradingSession::new("EUR", 1_000.0).unwrap();
    let first = limit(&mut session, "ADA", OrderSide::Buy, 1.0, 100.0);
    let second = limit(&mut session, "ADA", OrderSide::Buy, 1.0, 120.0);
    settle(&mut session, first, execution(1.0, 100.0, 0.0, 2));
    settle(&mut session, second, execution(1.0, 120.0, 0.0, 3));
    let first_exit = limit(&mut session, "ADA", OrderSide::Sell, 1.0, 130.0);
    let second_exit = limit(&mut session, "ADA", OrderSide::Sell, 1.0, 130.0);
    let extra_exit = session.orders().submit(OrderRequest {
        symbol: "ADA".into(),
        side: OrderSide::Sell,
        order_type: OrderType::Limit { price: 130.0 },
        quantity: 0.1,
        created_at: 3,
    });
    assert!(extra_exit.is_err());
    settle(&mut session, second_exit, execution(1.0, 130.0, 0.0, 4));
    assert_eq!(
        session.trades().get(first).unwrap().available_quantity(),
        0.0
    );
    assert_eq!(session.trades().get(second).unwrap().realized_pnl, 10.0);
    session.orders().reject(first_exit, 5).unwrap();
    assert_eq!(
        session.positions().get("ADA").unwrap().available_quantity(),
        1.0
    );
    assert_eq!(
        session.trades().get(first).unwrap().available_quantity(),
        1.0
    );
    assert_eq!(session.positions().get("ADA").unwrap().cost, 100.0);
}

#[test]
fn full_fractional_exit_handles_fifo_roundoff() {
    let mut session = TradingSession::new("EUR", 1_000.0).unwrap();
    for (i, quantity) in [0.1, 0.2, 0.3].into_iter().enumerate() {
        let buy = limit(&mut session, "ADA", OrderSide::Buy, quantity, 100.0);
        settle(
            &mut session,
            buy,
            execution(quantity, 100.0, 0.0, i as i64 + 2),
        );
    }
    let quantity = session.positions().get("ADA").unwrap().amount;
    let sell = limit(&mut session, "ADA", OrderSide::Sell, quantity, 110.0);
    settle(&mut session, sell, execution(quantity, 110.0, 0.0, 5));
    assert_eq!(session.positions().get("ADA").unwrap().amount, 0.0);
    assert!(
        session
            .trades()
            .all()
            .all(|trade| trade.status() == TradeStatus::Closed)
    );
    assert!((session.portfolio().realized_pnl - 6.0).abs() < 1e-12);
}

#[test]
fn pending_limit_fills_when_touched_and_stop_limit_needs_a_later_bar() {
    let mut session = TradingSession::new("EUR", 1_000.0).unwrap();
    let order = limit(&mut session, "ADA", OrderSide::Buy, 1.0, 100.0);
    {
        let mut orders = session.orders();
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

    let mut orders = session.orders();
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
    let mut session = TradingSession::new("EUR", 1_000.0).unwrap();
    let id = session
        .orders()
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
    assert_eq!(session.portfolio().reserved_cash, 200.0);

    let bar = Bar::from_close(2, 110.0);
    assert!(session.orders().process_bar("DOT", bar).unwrap().is_empty());
    assert_eq!(session.orders().process_bar("ADA", bar).unwrap(), [id]);
    assert_eq!(session.orders().get(id).unwrap().filled_value, 220.0);
    assert_eq!(session.portfolio().available_cash, 780.0);
    assert_eq!(session.portfolio().reserved_cash, 0.0);
    assert_eq!(session.positions().get("ADA").unwrap().cost, 220.0);
}

#[test]
fn cover_requires_sufficient_short_units_without_reserving_cash_on_failure() {
    let mut session = TradingSession::new("EUR", 1_000.0).unwrap();
    let cover = |quantity| OrderRequest {
        symbol: "ADA".into(),
        side: OrderSide::Cover,
        order_type: OrderType::Limit { price: 80.0 },
        quantity,
        created_at: 3,
    };
    assert!(session.orders().submit(cover(1.0)).is_err());
    assert_eq!(session.portfolio().reserved_cash, 0.0);
    assert!(session.positions().get("ADA").is_none());

    let short = limit(&mut session, "ADA", OrderSide::Short, 1.0, 100.0);
    settle(&mut session, short, execution(1.0, 100.0, 0.0, 2));
    let portfolio = session.portfolio().clone();
    assert!(session.orders().submit(cover(1.5)).is_err());
    assert_eq!(session.portfolio(), &portfolio);
    assert_eq!(session.orders().pending().count(), 0);
    let position = session.positions().get("ADA").unwrap();
    assert_eq!(position.amount, -1.0);
    assert_eq!(position.available_quantity(), 1.0);
    assert_eq!(
        session.trades().get(short).unwrap().available_quantity(),
        1.0
    );
}

#[test]
fn unrelated_pending_exit_does_not_delay_trade_close() {
    let mut session = TradingSession::new("EUR", 1_000.0).unwrap();
    let ada_buy = limit(&mut session, "ADA", OrderSide::Buy, 1.0, 100.0);
    let dot_buy = limit(&mut session, "DOT", OrderSide::Buy, 1.0, 100.0);
    settle(&mut session, ada_buy, execution(1.0, 100.0, 0.0, 2));
    settle(&mut session, dot_buy, execution(1.0, 100.0, 0.0, 2));
    let ada_sell = limit(&mut session, "ADA", OrderSide::Sell, 1.0, 120.0);
    let dot_sell = limit(&mut session, "DOT", OrderSide::Sell, 1.0, 120.0);
    settle(&mut session, ada_sell, execution(1.0, 120.0, 0.0, 3));

    assert_eq!(
        session.trades().get(ada_buy).unwrap().status(),
        TradeStatus::Closed
    );
    let dot = session.trades().get(dot_buy).unwrap();
    assert_eq!(dot.status(), TradeStatus::Open);
    assert_eq!(dot.available_quantity(), 0.0);
    assert!(session.orders().get(dot_sell).unwrap().status.is_pending());
    assert_eq!(session.positions().get("DOT").unwrap().cost, 100.0);
    assert_eq!(session.portfolio().realized_pnl, 20.0);
}
