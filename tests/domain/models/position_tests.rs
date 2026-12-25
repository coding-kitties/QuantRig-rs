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
        let position = Position {
            symbol: "BTC".into(),
            amount,
            cost: amount.abs() * 100.0,
            reserved_quantity,
        };
        assert_eq!(position.available_quantity(), available);
    }
}
