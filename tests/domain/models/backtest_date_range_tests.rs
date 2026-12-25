use quantrig_rs::domain::{BacktestError, backtesting::BacktestDateRange};

#[test]
fn accepts_intraday_bounds_without_truncating_to_dates() {
    let start = 1_704_067_200;
    let end = start + 90 * 60;
    let range = BacktestDateRange::new(start, end).unwrap();
    assert_eq!((range.start(), range.end()), (start, end));
}

#[test]
fn rejects_equal_or_reversed_bounds() {
    for (start, end) in [(42, 42), (43, 42)] {
        assert_eq!(
            BacktestDateRange::new(start, end).unwrap_err(),
            BacktestError::InvalidInput("range start must precede end"),
        );
    }
}
