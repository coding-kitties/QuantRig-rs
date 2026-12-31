use super::*;
use quantrig_rs::app::TradingCost;

#[test]
fn event_fees_and_funding_match_all_accounting_backends() {
    use quantrig_rs::app::{ScheduledDeposit, SnapshotInterval};
    let (app, study) = cycle(BacktestMode::EventDriven);
    let mut options = BacktestRunConfiguration {
        snapshot_interval: SnapshotInterval::EveryTransaction,
        trading_costs: vec![TradingCost {
            fee_percentage: 0.5,
            slippage_percentage: 0.1,
            ..Default::default()
        }],
        deposit_schedule: vec![ScheduledDeposit::Once {
            timestamp: study.window.train_range.start(),
            amount: 50.,
        }],
        ..Default::default()
    };
    let reference = app
        .run_backtest(&Cycle(25.), options.for_study(&study))
        .unwrap();
    for state in [EventStateBackend::Memory, EventStateBackend::Sql] {
        options.event_state_backend = state;
        let run = app
            .run_backtest(&Cycle(25.), options.for_study(&study))
            .unwrap();
        assert_eq!(run.fills, reference.fills);
        assert!((run.final_equity - reference.final_equity).abs() < 1e-10);
        for (snapshot, expected) in run
            .portfolio_snapshots
            .iter()
            .zip(&reference.portfolio_snapshots)
        {
            assert!((snapshot.total_net_gain - expected.total_net_gain).abs() < 1e-10);
        }
    }
}

#[test]
fn symbol_overrides_market_and_both_sides_pay_fees_and_slippage() {
    let options = BacktestRunConfiguration {
        trading_costs: vec![
            TradingCost {
                symbol: Some("BTC".into()),
                fee_percentage: 0.1,
                slippage_percentage: 0.5,
                ..Default::default()
            },
            TradingCost {
                market: Some("BITVAVO".into()),
                fee_percentage: 1.,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    for mode in MODES {
        let (app, mut study) = cycle(mode);
        study.initial_capital = 10_000.;
        let strategy = Scenario::new(&[(SignalSide::OpenLong, 110.), (SignalSide::CloseLong, 90.)]);
        let run = app
            .run_backtest(&strategy, options.for_study(&study))
            .unwrap();
        let (buy, sell) = (&run.fills[0], &run.fills[1]);
        let trades = run.trades().unwrap();
        assert!((trades[0].total_fees - buy.fee - sell.fee).abs() < 1e-10);
        assert!((trades[0].realized_pnl - (run.final_equity - study.initial_capital)).abs() < 1e-9);
        let quantity = if mode == BacktestMode::Vector {
            1998. / 110.55
        } else {
            2000. / 110.
        };
        let fee = if mode == BacktestMode::Vector {
            2.
        } else {
            quantity * 110.55 * 0.001
        };
        assert!((buy.quantity - quantity).abs() < 1e-10);
        assert!((buy.price - 110.55).abs() < 1e-10 && (sell.price - 89.55).abs() < 1e-10);
        assert!(
            (buy.fee - fee).abs() < 1e-10 && (sell.fee - quantity * 89.55 * 0.001).abs() < 1e-10
        );
        assert!(
            (run.final_equity - (10_000. + quantity * (89.55 * 0.999 - 110.55) - fee)).abs() < 1e-9
        );
        study.universe.symbol = "DOT".into();
        assert_eq!(options.trading_cost(&study.universe).fee_percentage, 1.);
        study.universe.market = "OTHER".into();
        assert_eq!(
            options.trading_cost(&study.universe),
            TradingCost::default()
        );
    }
}
