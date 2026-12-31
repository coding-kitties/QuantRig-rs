use super::*;
use quantrig_rs::infrastructure::data_providers::{InMemoryOhlcvDataProvider, OhlcvBar};

struct DailyClose;

impl ConfluenceScoringStrategy for DailyClose {
    fn algorithm_id(&self) -> &str {
        "daily-close"
    }
    fn schedule(&self) -> Schedule {
        Schedule::every(TimeFrame::Hour)
    }
    fn position_sizes(&self) -> Vec<PositionSize> {
        vec![PositionSize::percentage("BTC", 20.)]
    }
    fn data_sources(&self) -> Vec<DataSource> {
        vec![
            DataSource::ohlcv("BTC/EUR", TimeFrame::Hour)
                .identifier("hour")
                .market("BITVAVO"),
            DataSource::ohlcv("BTC/EUR", TimeFrame::Day)
                .identifier("daily")
                .market("BITVAVO"),
        ]
    }
    fn indicator_configs(&self) -> Vec<IndicatorConfig> {
        vec![
            indicator()
                .data_source("daily")
                .execution(IndicatorExecution::Precompute),
        ]
    }
    fn confluence_cards(&self) -> Vec<ConfluenceScoreConfig> {
        vec![card(
            "enter",
            SignalSide::OpenLong,
            125.,
            Comparison::GreaterThan,
        )]
    }
}

#[test]
fn daily_signal_is_not_visible_to_hourly_execution_until_close() {
    let candle = |hour: i64, price: f64| OhlcvBar {
        timestamp: START + hour * 3600,
        open: price,
        high: price,
        low: price,
        close: price,
        volume: 1.,
    };
    let mut app = create_app(AppConfig::default());
    app.add_ohlcv_provider(
        "hour",
        InMemoryOhlcvDataProvider::new(
            (0..48)
                .map(|h| candle(h, if h == 23 { 150. } else { 100. }))
                .collect(),
        ),
    )
    .unwrap();
    app.add_ohlcv_provider(
        "daily",
        InMemoryOhlcvDataProvider::new(vec![candle(0, 150.), candle(24, 100.)]),
    )
    .unwrap();
    let run = app
        .run_backtest(&DailyClose, &study("daily", START, 0, 24))
        .unwrap();
    assert_eq!(run.fills.len(), 1);
    assert_eq!(
        (run.fills[0].timestamp, run.fills[0].price),
        (START + 86400, 150.)
    );
}
