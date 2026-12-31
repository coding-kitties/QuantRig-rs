use super::*;
use quantrig_rs::app::StopLoss;

#[test]
fn trailing_stop_follows_the_peak_not_the_entry() {
    for mode in MODES {
        let (app, study) = synthetic(
            mode,
            &[(100., 100.), (100., 120.), (120., 105.), (105., 100.)],
        );
        let mut strategy = Scenario::new(&[(SignalSide::OpenLong, 100.)]);
        let settings = BacktestRunConfiguration {
            protective_orders: true,
            ..Default::default()
        };
        strategy.rules.stop_loss = Some(StopLoss::Trailing(0.1));
        let trailing = app
            .run_backtest(&strategy, settings.for_study(&study))
            .unwrap();
        assert_eq!(trailing.fills[1].price, 108.);
        strategy.rules.stop_loss = Some(StopLoss::Fixed(0.1));
        let fixed = app
            .run_backtest(&strategy, settings.for_study(&study))
            .unwrap();
        assert_eq!(fixed.fills.len(), 1);
    }
}

#[test]
fn separate_take_profit_levels_close_the_short_before_the_long() {
    for mode in MODES {
        let (app, study) = synthetic(mode, &[(100., 100.), (100., 95.), (95., 75.), (75., 150.)]);
        let mut strategy =
            Scenario::new(&[(SignalSide::OpenLong, 100.), (SignalSide::OpenShort, 100.)]);
        strategy.rules.take_profit = Some(0.5);
        strategy.short_rules = Some(LongRules {
            take_profit: Some(0.25),
            ..Default::default()
        });
        let settings = BacktestRunConfiguration {
            hedge_mode: true,
            protective_orders: true,
            ..Default::default()
        };
        let run = app
            .run_backtest(&strategy, settings.for_study(&study))
            .unwrap();
        assert_eq!(
            (run.fills[2].signal, run.fills[2].price),
            (Signal::CloseShort, 75.)
        );
        assert_eq!(
            (run.fills[3].signal, run.fills[3].price),
            (Signal::CloseLong, 150.)
        );
        assert_eq!(run.final_equity, 115.);
    }
}

#[test]
fn buy_cooldown_does_not_block_covering_the_short() {
    for mode in MODES {
        let (app, study) = synthetic(mode, &[(100., 100.), (100., 95.), (95., 90.)]);
        let mut strategy = Scenario::new(&[
            (SignalSide::OpenLong, 100.),
            (SignalSide::OpenShort, 100.),
            (SignalSide::CloseLong, 95.),
            (SignalSide::CloseShort, 95.),
        ]);
        strategy.rules.exit_cooldown_bars = 3;
        strategy.short_rules = Some(LongRules::default());
        let settings = BacktestRunConfiguration {
            hedge_mode: true,
            ..Default::default()
        };
        let run = app
            .run_backtest(&strategy, settings.for_study(&study))
            .unwrap();
        assert_eq!(
            run.events(None, Some("in_cooldown_rule"))
                .next()
                .unwrap()
                .signal,
            Signal::CloseLong
        );
        assert_eq!(run.fills[2].signal, Signal::CloseShort);
        assert_eq!(run.portfolio_snapshots.last().unwrap().long_exposure(), 20.);
    }
}
