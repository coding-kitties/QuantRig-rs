use super::*;

#[test]
fn hedged_legs_have_separate_costs_and_independent_exits() {
    for mode in MODES {
        let (app, study) = synthetic(
            mode,
            &[
                (100., 100.),
                (100., 95.),
                (95., 80.),
                (80., 70.),
                (70., 70.),
            ],
        );
        let strategy = Scenario::new(&[
            (SignalSide::OpenShort, 100.),
            (SignalSide::OpenLong, 100.),
            (SignalSide::CloseLong, 80.),
            (SignalSide::CloseShort, 70.),
        ]);
        let mut settings = BacktestRunConfiguration {
            hedge_mode: true,
            snapshot_interval: quantrig_rs::app::SnapshotInterval::StrategyIteration,
            ..Default::default()
        };
        let result = app
            .run_backtest(&strategy, settings.for_study(&study))
            .unwrap();
        assert_eq!(
            result.fills.iter().map(|f| f.signal).collect::<Vec<_>>(),
            [
                Signal::OpenLong,
                Signal::OpenShort,
                Signal::CloseLong,
                Signal::CloseShort
            ]
        );
        let legs = &result.portfolio_snapshots[1];
        assert_eq!(
            (
                legs.long_exposure(),
                legs.short_exposure(),
                legs.net_exposure()
            ),
            (20., 20., 0.)
        );
        assert_eq!(result.final_equity, 102.);
        settings.hedge_mode = false;
        let netted = app
            .run_backtest(&strategy, settings.for_study(&study))
            .unwrap();
        assert_eq!(netted.fills.len(), 2);
        assert_eq!(netted.final_equity, 96.);
    }
}

#[test]
fn hedge_stops_close_only_the_losing_leg_and_capital_is_not_reused() {
    for mode in MODES {
        let (app, study) = synthetic(mode, &[(100., 100.), (100., 90.), (90., 75.), (75., 70.)]);
        let mut strategy =
            Scenario::new(&[(SignalSide::OpenLong, 100.), (SignalSide::OpenShort, 100.)]);
        strategy.rules.stop_loss = Some(quantrig_rs::app::StopLoss::Fixed(0.25));
        let options = BacktestRunConfiguration {
            hedge_mode: true,
            protective_orders: true,
            ..Default::default()
        };
        let run = app
            .run_backtest(&strategy, options.for_study(&study))
            .unwrap();
        assert_eq!(run.fills.len(), 3);
        assert_eq!(run.fills[2].signal, Signal::CloseLong);
        assert_eq!(
            run.portfolio_snapshots.last().unwrap().short_exposure(),
            20.
        );
        strategy.size = 80.;
        let limited = app
            .run_backtest(&strategy, options.for_study(&study))
            .unwrap();
        assert_eq!(
            limited.events(None, Some("insufficient_capital")).count(),
            1
        );
        assert!(!limited.fills.iter().any(|f| f.signal == Signal::OpenShort));
    }
}
