use super::*;
use quantrig_rs::app::{ScheduledDeposit, SnapshotInterval};

#[test]
fn recurring_and_one_shot_deposits_credit_cash_not_profit() {
    let (app, study) = cycle(BacktestMode::Vector);
    let start = study.window.train_range.start();
    let settings = BacktestRunConfiguration {
        deposit_schedule: vec![
            ScheduledDeposit::Recurring {
                interval_seconds: 3 * STEP,
                amount: 100.,
            },
            ScheduledDeposit::Once {
                timestamp: start + 4 * STEP,
                amount: 500.,
            },
            ScheduledDeposit::Once {
                timestamp: start - 1,
                amount: 999.,
            },
        ],
        snapshot_interval: SnapshotInterval::StrategyIteration,
        ..Default::default()
    };
    let run = app
        .run_backtest(
            &Scenario::new(&[(SignalSide::OpenLong, 999.)]),
            settings.for_study(&study),
        )
        .unwrap();
    assert_eq!(
        run.deposits,
        [
            (start + 3 * STEP, 100.),
            (start + 4 * STEP, 500.),
            (start + 6 * STEP, 100.),
            (start + 9 * STEP, 100.)
        ]
    );
    assert_eq!(run.final_equity, 900.);
    assert_eq!(
        run.portfolio_snapshots
            .iter()
            .map(|s| s.cash_flow)
            .sum::<f64>(),
        800.
    );
    assert_eq!(run.portfolio_snapshots.last().unwrap().total_net_gain, 0.);
}
