use quantrig_rs::domain::models::{Execution, OrderRequest, OrderSide, OrderType, TradeStatus};
use quantrig_rs::services::trading::TradingSession;

#[test]
fn reserving_an_entire_trade_does_not_close_it() {
    let mut session = TradingSession::new("EUR", 1_000.0).unwrap();
    let request = |side, quantity| OrderRequest {
        symbol: "BTC".into(),
        side,
        order_type: OrderType::Limit { price: 100.0 },
        quantity,
        created_at: 1,
    };
    let execution = |quantity| Execution {
        quantity,
        price: 100.0,
        fee: 0.0,
        timestamp: 2,
    };
    let buy = session
        .orders()
        .submit(request(OrderSide::Buy, 1.5))
        .unwrap();
    session.orders().fill(buy, execution(1.5)).unwrap();
    let partial_exit = session
        .orders()
        .submit(request(OrderSide::Sell, 0.5))
        .unwrap();
    assert_eq!(session.trades().get(buy).unwrap().available_quantity(), 1.0);

    let last_exit = session
        .orders()
        .submit(request(OrderSide::Sell, 1.0))
        .unwrap();
    let trade = session.trades().get(buy).unwrap();
    assert_eq!(trade.available_quantity(), 0.0);
    assert_eq!(trade.status(), TradeStatus::Open);

    session.orders().fill(partial_exit, execution(0.5)).unwrap();
    session.orders().fill(last_exit, execution(1.0)).unwrap();
    let trade = session.trades().get(buy).unwrap();
    assert_eq!(trade.available_quantity(), 0.0);
    assert_eq!(trade.status(), TradeStatus::Closed);
}
