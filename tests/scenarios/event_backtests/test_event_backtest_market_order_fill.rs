use super::*;

#[test]
fn next_open_not_signal_open_or_next_close_and_no_pending_state_leaks() {
    let (app, mut study) = synthetic(
        BacktestMode::EventDriven,
        &[(95., 100.), (110., 115.), (120., 125.), (130., 135.)],
    );
    let strategy = Scenario::new(&[(SignalSide::OpenLong, 100.), (SignalSide::CloseLong, 125.)]);
    let run = app.run_backtest(&strategy, &study).unwrap();
    assert_eq!(
        run.fills.iter().map(|f| f.price).collect::<Vec<_>>(),
        [110., 130.]
    );
    study.window.train_range = BacktestDateRange::new(START + 2 * STEP, START + 4 * STEP).unwrap();
    let later = app.run_backtest(&strategy, &study).unwrap();
    assert!(later.fills.is_empty());
    assert_eq!(later.final_equity, study.initial_capital);
    study.window.train_range = BacktestDateRange::new(START, START + STEP).unwrap();
    study.window.warmup_start = None;
    assert!(
        app.run_backtest(&strategy, &study)
            .unwrap()
            .fills
            .is_empty()
    );
}
