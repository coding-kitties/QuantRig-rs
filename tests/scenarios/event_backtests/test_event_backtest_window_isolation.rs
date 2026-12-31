use super::*;

#[test]
fn multi_year_window_isolates_warmup_and_preflights_memory() {
    let (app, mut study) = fixture(
        BacktestMode::EventDriven,
        "2022-12-03-00-00_2024-12-02-00-00",
    );
    let start = 1_670_025_600;
    study.window.warmup_start = Some(start);
    study.window.train_range = BacktestDateRange::new(start + 86400, start + 730 * 86400).unwrap();
    let settings = BacktestRunConfiguration {
        min_available_memory_mb: Some(u64::MAX >> 20),
        ..Default::default()
    };
    assert!(matches!(
        app.run_backtest(&Cycle(50.), settings.for_study(&study)),
        Err(BacktestError::Resource(_))
    ));
    let result = app.run_backtest(&Cycle(50.), &study).unwrap();
    assert_eq!(result.equity.first().unwrap().timestamp, start + 86400);
    assert_eq!(result.equity.last().unwrap().timestamp, start + 730 * 86400);
    assert_eq!(result.equity.len(), 729 * 12 + 1);
}
