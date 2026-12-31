use super::*;

#[test]
fn storage_and_checkpoint_keys_isolate_parameters_and_windows() {
    let (app, mut study) = cycle(BacktestMode::Vector);
    let dir = tempfile::tempdir().unwrap();
    let mut options = BacktestRunConfiguration {
        backtest_storage_directory: Some(dir.path().into()),
        ..Default::default()
    };
    let results = app
        .run_backtests(&[&Cycle(20.), &Cycle(40.)], options.for_study(&study))
        .unwrap();
    assert_ne!(results[0].run_id, results[1].run_id);
    let checkpoint = dir.path().join(format!(
        "{}.checkpoint.json.gz",
        results[0].run_id.as_ref().unwrap()
    ));
    std::fs::write(&checkpoint, b"stale").unwrap();
    options.use_checkpoints = false;
    assert_eq!(
        app.run_backtest(&Cycle(20.), options.for_study(&study))
            .unwrap()
            .fills,
        results[0].fills
    );
    assert_eq!(std::fs::read(checkpoint).unwrap(), b"stale");
    options.use_checkpoints = true;
    study.window.train_range =
        BacktestDateRange::new(START + 11 * STEP, START + 17 * STEP).unwrap();
    let later = app
        .run_backtest(&Cycle(20.), options.for_study(&study))
        .unwrap();
    assert_ne!(later.run_id, results[0].run_id);
    assert_eq!(later.fills.len(), 2);
    assert_eq!(later.fills[0].signal, Signal::OpenShort);
    assert_eq!(later.final_equity, 105.);
}
