use quantrig_rs::domain::models::Position;

#[test]
fn position_availability_uses_absolute_holdings_and_cannot_be_negative() {
    for (amount, reserved_quantity, available) in [
        (2.0, 0.75, 1.25),
        (-2.0, 0.75, 1.25),
        (-2.0, 2.0, 0.0),
        (0.0, 0.0, 0.0),
        (-2.0, 2.0 + 2.0 * f64::EPSILON, 0.0),
    ] {
        let mut position = Position::new("BTC", amount, amount.abs() * 100.0).unwrap();
        position.reserved_quantity = reserved_quantity;
        assert_eq!(position.available_quantity(), available);
    }
}

#[test]
fn hedged_legs_preserve_gross_exposure_when_net_is_flat() {
    let mut position = Position::hedged("btc", 2.0, 2.0, 80.0, 90.0).unwrap();
    assert_eq!(position.symbol, "BTC");
    assert_eq!((position.amount, position.cost), (0.0, 0.0));
    assert_eq!(position.gross_amount(), 4.0);
    assert_eq!((position.net_cost(), position.gross_cost()), (-10.0, 170.0));
    position.set_net(-1.0, 50.0).unwrap();
    assert_eq!((position.long_cost, position.short_cost), (0.0, 50.0));
    assert!(Position::hedged("BTC", -1.0, 0.0, 0.0, 0.0).is_err());
}
