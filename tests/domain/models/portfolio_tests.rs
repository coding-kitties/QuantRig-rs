use quantrig_rs::domain::models::Portfolio;

#[test]
fn moving_cash_into_reserve_does_not_change_portfolio_cash() {
    let mut portfolio = Portfolio {
        trading_symbol: "EUR".into(),
        initial_cash: 1_000.0,
        available_cash: 865.0,
        reserved_cash: 0.0,
        realized_pnl: 25.0,
        fees: 10.0,
    };
    let before = portfolio.cash();
    portfolio.available_cash -= 300.0;
    portfolio.reserved_cash += 300.0;

    assert_eq!(before, 865.0);
    assert_eq!(portfolio.cash(), before);
    assert_ne!(portfolio.cash(), portfolio.available_cash);
}
