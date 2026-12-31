use super::*;

#[test]
fn scale_out_releases_fifo_cost_and_full_exit_releases_the_remainder() {
    let prices = [
        (110., 110.),
        (110., 115.),
        (115., 115.),
        (115., 118.),
        (118., 90.),
        (90., 90.),
    ];
    for mode in MODES {
        let (app, study) = synthetic(mode, &prices);
        let settings = BacktestRunConfiguration {
            snapshot_interval: quantrig_rs::app::SnapshotInterval::EveryTransaction,
            ..Default::default()
        };
        let run = app
            .run_backtest(&StagedLong, settings.for_study(&study))
            .unwrap();
        assert_eq!(
            run.fills
                .iter()
                .map(|f| f.source.as_str())
                .collect::<Vec<_>>(),
            ["buy", "add", "reduce", "exit"]
        );
        let half = (40. / 110. + 40. / 115.) / 2.;
        let trades = run.trades().unwrap();
        assert_eq!(trades.len(), 2);
        let first = trades[0].closed_prices();
        let second = trades[1].closed_prices();
        assert_eq!((first.len(), second.len()), (2, 1));
        assert!((first[0] - 118.).abs() < 1e-10);
        assert!((first[1] - 90.).abs() < 1e-10 && (second[0] - 90.).abs() < 1e-10);
        assert_eq!(
            trades[0].orders[1].details.metadata["order_reason"],
            "scale_out"
        );
        assert!((run.fills[2].quantity - half).abs() < 1e-12);
        assert!((run.portfolio_snapshots[2].long_exposure() - (80. - half * 110.)).abs() < 1e-10);
        assert_eq!(run.portfolio_snapshots[3].gross_exposure(), 0.);
        assert!((run.final_equity - (20. + half * (118. + 90.))).abs() < 1e-9);
    }
}
#[test]
fn staged_entries_close_both_lots_and_profit_exits_wait_for_execution() {
    for (mode, exit) in [
        (BacktestMode::Vector, 150.),
        (BacktestMode::EventDriven, 200.),
    ] {
        let (app, study) = fixture(mode, "SCALING_FAST");
        let result = app.run_backtest(&StagedLong, &study).unwrap();
        assert_eq!(result.fills.len(), 3);
        assert_eq!(result.fills[2].signal, Signal::CloseLong);
        assert!(
            (result.fills[0].quantity + result.fills[1].quantity - result.fills[2].quantity).abs()
                < 1e-12
        );
        let (app, study) = fixture(mode, "RISK_RULE_HOOKS");
        let result = app.run_backtest(&StagedLong, &study).unwrap();
        assert_eq!(result.fills[1].signal, Signal::CloseLong);
        assert_eq!(result.fills[1].price, exit);
    }
}
