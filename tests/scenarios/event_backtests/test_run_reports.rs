use super::*;

#[test]
fn reports_replay_checkpoints_and_signals_round_trip() {
    let (app, study) = cycle(BacktestMode::EventDriven);
    let dir = tempfile::tempdir().unwrap();
    let mut options = BacktestRunConfiguration {
        backtest_storage_directory: Some(dir.path().into()),
        signal_storage_directory: Some(dir.path().into()),
        ..Default::default()
    };
    let first = app
        .run_backtest(&Cycle(50.), options.for_study(&study))
        .unwrap();
    let id = first.run_id.unwrap();
    let checkpoint = dir.path().join(format!("{id}.checkpoint.json.gz"));
    assert_eq!(
        app.run_backtest(&Cycle(50.), options.for_study(&study))
            .unwrap()
            .fills,
        first.fills
    );
    std::fs::write(&checkpoint, b"broken").unwrap();
    assert!(
        app.run_backtest(&Cycle(50.), options.for_study(&study))
            .is_err()
    );
    options.capture_run_reports = true;
    options.persist_run_reports = true;
    let replay = app
        .run_backtest(&Cycle(50.), options.for_study(&study))
        .unwrap();
    assert_eq!(replay.run_reports.len(), 12);
    assert_eq!(
        load_run_reports(dir.path(), &id).unwrap(),
        replay.run_reports
    );
    let signals = load_signals(dir.path(), &id).unwrap();
    assert_eq!(signals.len(), 12);
    assert_eq!(signals[0].signal, Signal::OpenLong);
    assert_eq!(replay.run_reports[1].fill_index, Some(0));
}
