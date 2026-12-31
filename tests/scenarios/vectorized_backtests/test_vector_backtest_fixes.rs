use super::*;

#[test]
fn repeated_entry_is_a_rejected_signal_not_a_second_fill() {
    let (app, study) = synthetic(
        BacktestMode::Vector,
        &[(100., 100.), (100., 100.), (105., 105.)],
    );
    let run = app
        .run_backtest(&Scenario::new(&[(SignalSide::OpenLong, 100.)]), &study)
        .unwrap();
    assert_eq!(run.fills.len(), 1);
    let rejected = run
        .events(Some("BTC"), Some("already_in_position"))
        .next()
        .unwrap();
    assert_eq!(rejected.timestamp, START + 2 * STEP);
    assert_eq!(rejected.fill_index, None);
}
