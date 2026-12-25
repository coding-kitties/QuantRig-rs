use quantrig_rs::domain::models::{Execution, OrderRequest, OrderSide, OrderStatus, OrderType};
use quantrig_rs::services::trading::TradingSession;

#[test]
fn pending_status_and_unfilled_quantity_are_independent() {
    let mut session = TradingSession::new("EUR", 1_000.0).unwrap();
    let mut orders = session.orders();
    let id = orders
        .submit(OrderRequest {
            symbol: "BTC".into(),
            side: OrderSide::Buy,
            order_type: OrderType::Limit { price: 100.0 },
            quantity: 3.0,
            created_at: 1,
        })
        .unwrap();
    let order = orders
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

    let mut order = order.clone();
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
        let mut session = TradingSession::new("EUR", 1_000.0).unwrap();
        session
            .orders()
            .submit(OrderRequest {
                symbol: "BTC".into(),
                side: OrderSide::Buy,
                order_type,
                quantity: 1.0,
                created_at: 1,
            })
            .unwrap();
        assert_eq!(session.portfolio().reserved_cash, expected);
    }
}
