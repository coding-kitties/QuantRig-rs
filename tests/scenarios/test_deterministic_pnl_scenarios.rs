use super::*;
use quantrig_rs::app::StopLoss;

fn deterministic(
    mode: BacktestMode,
    short: bool,
    cooldown: usize,
) -> quantrig_rs::app::BacktestResult {
    let (file, start, entry, exit, manual) = if short {
        (
            "DET_SHORT",
            1_612_137_600,
            SignalSide::OpenShort,
            SignalSide::CloseShort,
            110.,
        )
    } else {
        (
            "DET_LONG",
            1_609_459_200,
            SignalSide::OpenLong,
            SignalSide::CloseLong,
            90.,
        )
    };
    let (app, _) = fixture(mode, file);
    let mut study = study(file, start, 6, 18);
    study.initial_capital = 1000.;
    let mut strategy = Scenario::new(&[(entry, 100.), (exit, manual)]);
    strategy.fixed = Some(200.);
    strategy.rules = LongRules {
        take_profit: Some(0.5),
        stop_loss: Some(StopLoss::Fixed(0.25)),
        entry_cooldown_bars: cooldown,
        ..Default::default()
    };
    let settings = BacktestRunConfiguration {
        protective_orders: true,
        dynamic_position_sizing: true,
        ..Default::default()
    };
    app.run_backtest(&strategy, settings.for_study(&study))
        .unwrap()
}

#[test]
fn fixed_profit_stop_and_manual_exit_match_exact_long_and_short_pnl() {
    for mode in MODES {
        for short in [false, true] {
            let run = deterministic(mode, short, 0);
            assert_eq!(run.fills.len(), 6);
            let trades = run.trades().unwrap();
            assert_eq!(
                trades.iter().map(|t| t.realized_pnl).collect::<Vec<_>>(),
                [100., -50., -20.]
            );
            assert!(
                trades
                    .iter()
                    .all(|t| t.is_short() == short && t.closed_at.is_some())
            );
            for (pair, gain) in run.fills.chunks_exact(2).zip([100., -50., -20.]) {
                assert_eq!(
                    (pair[0].price, pair[0].quantity, pair[1].quantity),
                    (100., 2., 2.)
                );
                assert_eq!(
                    (pair[1].price - pair[0].price) * if short { -2. } else { 2. },
                    gain
                );
            }
            assert_eq!(run.events(Some("BTC"), Some("risk")).count(), 2);
            assert_eq!(run.final_equity, 1030.);
            assert_eq!(run.portfolio_snapshots.last().unwrap().unallocated, 1030.);
        }
    }
}

#[test]
fn profit_exit_arms_cooldown_and_excludes_the_losing_trade() {
    for mode in MODES {
        let run = deterministic(mode, false, 4);
        assert_eq!(run.fills.len(), 4);
        assert_eq!(run.final_equity, 1080.);
        assert_eq!(run.events(None, Some("in_cooldown_rule")).count(), 1);
    }
}
