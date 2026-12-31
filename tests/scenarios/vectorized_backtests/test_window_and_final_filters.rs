use super::*;

#[test]
fn window_and_final_filters_keep_metadata_and_exclude_previous_runs() {
    let (app, _) = cycle(BacktestMode::Vector);
    let windows = [study("first", START, 6, 10), study("second", START, 11, 17)];
    let dir = tempfile::tempdir().unwrap();
    let options = BacktestRunConfiguration {
        backtest_storage_directory: Some(dir.path().into()),
        show_progress: false,
        ..Default::default()
    };
    let active = Scenario::new(&[
        (SignalSide::OpenLong, 110.),
        (SignalSide::CloseLong, 90.),
        (SignalSide::OpenShort, 120.),
        (SignalSide::CloseShort, 90.),
    ]);
    let idle = Scenario::new(&[(SignalSide::OpenLong, 999.)]);
    let run = || {
        app.run_backtest_windows(
            &[&active, &idle, &Cycle(50.)],
            &windows,
            &options,
            |window| window.fills.len() >= 2,
            |runs| runs[0].fills[0].quantity < 0.3,
        )
        .unwrap()
    };
    for results in [run(), run()] {
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].len(), 2);
        for window in &results[0] {
            assert_eq!(window.metadata["instrument"], "BTC");
            assert_eq!(window.metadata["version"], 1);
        }
        assert_eq!(results[0][1].final_equity, 105.);
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 5);
}
