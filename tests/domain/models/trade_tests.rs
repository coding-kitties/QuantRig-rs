use super::order_tests::funded_container;
use quantrig_rs::domain::models::{
    Execution, OrderDetails, OrderRequest, OrderSide, OrderType, RiskRule, Trade, TradeStatus,
};

#[test]
fn short_lot_tracks_trailing_rules_marks_and_fees_until_close() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let trades = container.trade_service(portfolio_id).unwrap();
    let request = |side| OrderRequest {
        symbol: "BTC".into(),
        side,
        order_type: OrderType::Market {
            estimated_price: 100.0,
        },
        quantity: 2.0,
        created_at: 1,
    };
    let fill = |price, timestamp| Execution {
        quantity: 2.0,
        price,
        fee: 1.0,
        timestamp,
    };
    let rule = RiskRule {
        trailing: true,
        sell_percentage: 50.0,
        ..RiskRule::new(10.0)
    };
    let id = orders
        .submit_with_details(
            request(OrderSide::Short),
            OrderDetails {
                pending_stop_losses: vec![rule],
                pending_take_profits: vec![rule],
                ..Default::default()
            },
        )
        .unwrap();
    orders.fill(id, fill(100.0, 2)).unwrap();
    let mut trade = trades.get(id).unwrap().unwrap();
    assert_eq!(trade.take_profits[0].take_profit_price, None);
    trade.update_price(80.0, 1802);
    assert_eq!(trade.duration(), Some(0.5));
    assert_eq!(trade.low_water_mark_datetime, Some(1802));
    assert_eq!(trade.high_water_mark, Some(100.0));
    assert_eq!(trade.net_gain_percentage(), 20.0);
    assert_eq!(trade.stop_losses[0].level.remaining_sell_amount(), 1.0);
    assert!(trade.stop_losses[0].has_triggered(88.0));
    assert!(!trade.take_profits[0].has_triggered(88.0));
    assert!(trade.take_profits[0].has_triggered(89.0));
    let encoded = serde_json::to_string(&trade).unwrap();
    assert_eq!(serde_json::from_str::<Trade>(&encoded).unwrap(), trade);

    let exit = orders.submit(request(OrderSide::Cover)).unwrap();
    orders.fill(exit, fill(90.0, 3602)).unwrap();
    let trade = trades.get(id).unwrap().unwrap();
    assert_eq!(trade.duration(), Some(1.0));
    assert_eq!(trade.total_fees, 2.0);
    assert_eq!(trade.change(), 18.0);
    assert_eq!(trade.closed_prices(), vec![90.0]);
    assert!(!trade.stop_losses[0].level.active);
    assert!(!trade.take_profits[0].level.active);
}

#[test]
fn reserving_an_entire_trade_does_not_close_it() {
    let (container, portfolio_id) = funded_container();
    let orders = container.order_service(portfolio_id).unwrap();
    let trades = container.trade_service(portfolio_id).unwrap();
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
    let buy = orders.submit(request(OrderSide::Buy, 1.5)).unwrap();
    orders.fill(buy, execution(1.5)).unwrap();
    let partial_exit = orders.submit(request(OrderSide::Sell, 0.5)).unwrap();
    assert_eq!(trades.get(buy).unwrap().unwrap().available_quantity(), 1.0);

    let last_exit = orders.submit(request(OrderSide::Sell, 1.0)).unwrap();
    let trade = trades.get(buy).unwrap().unwrap();
    assert_eq!(trade.available_quantity(), 0.0);
    assert_eq!(trade.status(), TradeStatus::Open);

    orders.fill(partial_exit, execution(0.5)).unwrap();
    orders.fill(last_exit, execution(1.0)).unwrap();
    let trade = trades.get(buy).unwrap().unwrap();
    assert_eq!(trade.available_quantity(), 0.0);
    assert_eq!(trade.status(), TradeStatus::Closed);
}
