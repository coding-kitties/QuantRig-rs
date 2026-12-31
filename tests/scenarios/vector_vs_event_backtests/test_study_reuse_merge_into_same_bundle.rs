use super::*;

#[test]
fn event_validation_merges_into_one_vector_study_without_duplicating_windows() {
    use quantrig_rs::services::backtesting::{load_study, merge_study};
    let dir = tempfile::tempdir().unwrap();
    let options = BacktestRunConfiguration {
        backtest_storage_directory: Some(dir.path().join("checkpoints")),
        ..Default::default()
    };
    let (vector, _) = cycle(BacktestMode::Vector);
    let (event, _) = cycle(BacktestMode::EventDriven);
    let windows = [study("sweep", START, 6, 10), study("sweep", START, 11, 17)];
    let runs = vector
        .run_backtest_windows(&[&Cycle(20.)], &windows, &options, |_| true, |_| true)
        .unwrap();
    merge_study(dir.path(), &runs[0]).unwrap();
    let validation = event
        .run_backtest(&Cycle(20.), options.for_study(&windows[1]))
        .unwrap();
    for _ in 0..2 {
        merge_study(dir.path(), std::slice::from_ref(&validation)).unwrap();
    }
    let merged = load_study(dir.path(), "sweep").unwrap();
    assert_eq!(merged.len(), 3);
    assert_eq!(merged.iter().filter(|r| r.event_driven).count(), 1);
    assert_eq!(
        merged.iter().find(|r| r.event_driven).unwrap().fills,
        validation.fills
    );
}
