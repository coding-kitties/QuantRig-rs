use quantrig_rs::app::{AppConfig, AppContainer, Portfolio, TradingStorage};
use quantrig_rs::domain::models::{
    Bar, Execution, Order, OrderDetails, OrderRequest, OrderSide, OrderStatus, OrderType,
};
use serde_json::json;

pub(super) fn funded_container() -> (AppContainer, u64) {
    let container = AppContainer::from_config(AppConfig {
        trading_storage: TradingStorage::InMemory,
        ..Default::default()
    });
    let portfolio = container
        .portfolio_service()
        .unwrap()
        .create(Portfolio::new("main", "EUR", 1_000.0, "TEST").unwrap())
        .unwrap();
    (container, portfolio.id)
}

#[test]
fn stop_trigger_preserves_trace_strategy_and_reservation() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let id = orders
        .submit_with_details(
            OrderRequest {
                symbol: "btc".into(),
                side: "buy".parse().unwrap(),
                order_type: OrderType::StopLimit {
                    stop_price: 100.0,
                    limit_price: 102.0,
                },
                quantity: 2.0,
                created_at: 1,
            },
            OrderDetails {
                metadata: serde_json::from_value(json!({
                    "strategy_id": "s1",
                    "score_card": {"score": 2},
                }))
                .unwrap(),
                ..Default::default()
            },
        )
        .unwrap();
    orders
        .process_bar("bTc", Bar::from_close(2, 101.0))
        .unwrap();
    let order = orders.get(id).unwrap();
    assert_eq!(order.symbol(), "BTC/EUR");
    assert_eq!(order.strategy_id(), Some("s1"));
    assert_eq!(order.details.metadata["decision_trace"]["score"], 2);
    assert_eq!(
        order.details.metadata["score_card"]["decision_trace_version"],
        1
    );
    assert!(order.is_stop_order() && order.is_triggered() && order.status.is_pending());
    assert_eq!(order.size(), 204.0);
    assert_eq!(order.available_amount(), 0.0);
    orders
        .process_bar("BTC", Bar::from_close(3, 101.0))
        .unwrap();
    assert_eq!(orders.get(id).unwrap().available_amount(), 2.0);
    assert_eq!(
        container
            .trade_service(portfolio_id)
            .unwrap()
            .get(id)
            .unwrap()
            .unwrap()
            .strategy_id
            .as_deref(),
        Some("s1")
    );
}

#[test]
fn detached_market_order_starts_unsubmitted() {
    let order = Order::new(
        OrderRequest {
            symbol: "btc".into(),
            side: OrderSide::Buy,
            order_type: OrderType::Market {
                estimated_price: 5.0,
            },
            quantity: 2.0,
            created_at: 1,
        },
        "eur",
    );
    assert_eq!(order.status, OrderStatus::Created);
    assert_eq!(order.symbol(), "BTC/EUR");
    assert_eq!(order.estimated_price(), Some(5.0));
    assert_eq!(order.size(), 10.0);
    assert_eq!(order.strategy_id(), None);
    assert!(!"created".parse::<OrderStatus>().unwrap().is_pending());
}

#[test]
fn pending_status_and_unfilled_quantity_are_independent() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let id = orders
        .submit(OrderRequest {
            symbol: "BTC".into(),
            side: OrderSide::Buy,
            order_type: OrderType::Limit { price: 100.0 },
            quantity: 3.0,
            created_at: 1,
        })
        .unwrap();
    let mut order = orders
        .fill(
            id,
            Execution {
                quantity: 1.25,
                price: 100.0,
                fee: 0.5,
                timestamp: 2,
            },
        )
        .unwrap();
    assert!(order.status.is_pending());
    assert_eq!(order.remaining_quantity(), 1.75);

    for status in [
        OrderStatus::Canceled,
        OrderStatus::Expired,
        OrderStatus::Rejected,
    ] {
        order.status = status;
        assert!(!order.status.is_pending());
        assert_eq!(order.remaining_quantity(), 1.75);
    }

    order.status = OrderStatus::Closed;
    order.filled_quantity = order.request.quantity;
    assert!(!order.status.is_pending());
    assert_eq!(order.remaining_quantity(), 0.0);
}

#[test]
fn order_type_uses_the_correct_price_for_cash_reservations() {
    for (order_type, expected) in [
        (
            OrderType::Market {
                estimated_price: 97.0,
            },
            97.0,
        ),
        (OrderType::Limit { price: 99.0 }, 99.0),
        (OrderType::Stop { stop_price: 100.0 }, 100.0),
        (
            OrderType::StopLimit {
                stop_price: 100.0,
                limit_price: 102.0,
            },
            102.0,
        ),
    ] {
        let (container, portfolio_id) = funded_container();
        container
            .order_service(portfolio_id)
            .unwrap()
            .submit(OrderRequest {
                symbol: "BTC".into(),
                side: OrderSide::Buy,
                order_type,
                quantity: 1.0,
                created_at: 1,
            })
            .unwrap();
        assert_eq!(
            container
                .portfolio_service()
                .unwrap()
                .get(portfolio_id)
                .unwrap()
                .reserved_cash,
            expected
        );
    }
}
