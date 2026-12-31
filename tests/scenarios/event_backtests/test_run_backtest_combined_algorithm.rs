use super::*;

#[test]
fn combined_event_strategies_share_one_cash_balance_and_keep_attribution() {
    for mode in MODES {
        let (mut app, study) = cycle(mode);
        use quantrig_rs::infrastructure::data_providers::{InMemoryOhlcvDataProvider, OhlcvBar};
        let prices = [
            50., 50., 50., 50., 50., 55., 50., 50., 60., 60., 60., 60., 60., 60., 60., 60., 60.,
        ];
        let candles = prices
            .iter()
            .enumerate()
            .map(|(i, &close)| {
                let open: f64 = prices[i.saturating_sub(1)];
                OhlcvBar {
                    timestamp: START + i as i64 * STEP,
                    open,
                    close,
                    high: open.max(close),
                    low: open.min(close),
                    volume: 1.,
                }
            })
            .collect();
        app.add_ohlcv_provider("DOT", InMemoryOhlcvDataProvider::new(candles))
            .unwrap();
        let mut btc = Scenario::new(&[(SignalSide::OpenLong, 110.), (SignalSide::CloseLong, 90.)]);
        btc.size = 75.;
        let mut dot = Scenario::new(&[(SignalSide::OpenLong, 55.), (SignalSide::CloseLong, 60.)]);
        dot.symbol = "DOT";
        dot.size = 50.;
        let result = app.run_combined_backtest(&[&btc, &dot], &study);
        if mode == BacktestMode::Vector {
            assert!(matches!(result, Err(BacktestError::InvalidInput(_))));
            continue;
        }
        let run = result.unwrap();
        assert_eq!(run.fills.len(), 4);
        for fill in &run.fills {
            assert_eq!(fill.strategy_id, fill.symbol);
        }
        assert_eq!(run.fills[0].symbol, "BTC");
        assert_eq!(run.fills[1].symbol, "DOT");
        assert!((run.fills[1].quantity - 25. / 55.).abs() < 1e-12);
        assert!((run.final_equity - (75. * 90. / 110. + 25. * 60. / 55.)).abs() < 1e-9);
        let trades = run.trades().unwrap();
        assert_eq!(trades.len(), 2);
        for trade in trades {
            assert_eq!(trade.strategy_id.as_deref(), Some(trade.symbol.as_str()));
        }
    }
}
