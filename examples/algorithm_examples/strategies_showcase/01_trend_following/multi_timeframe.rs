use quantrig_rs::app::{
    Bar, ConfluenceScoreConfig, ConfluenceScoringStrategy, DataSource, IndicatorConfig,
    IndicatorExecution, IndicatorOutputs, IndicatorRule, PositionSize, Schedule, SignalSide,
    TimeFrame,
};
use quantrig_rs::infrastructure::data_providers::OhlcvBar;

use super::{Market, indicators::ema_spread};

/// Demo bars start at midnight UTC and are contiguous. Discard the incomplete final day.
pub fn daily_bars(bars: &[Bar]) -> Vec<OhlcvBar> {
    let per_day = (TimeFrame::Day.seconds() / TimeFrame::TwoHours.seconds()) as usize;
    bars.chunks_exact(per_day)
        .map(|day| OhlcvBar {
            timestamp: day[0].timestamp,
            open: day[0].close,
            high: day.iter().map(|b| b.high).fold(f64::NEG_INFINITY, f64::max),
            low: day.iter().map(|b| b.low).fold(f64::INFINITY, f64::min),
            close: day[per_day - 1].close,
            volume: 0.0,
        })
        .collect()
}

/// Trade two-hour EMA momentum only when the last two completed daily closes are rising.
pub struct DailyConfirmation(
    /// Execution market and interval. The confirmation series always uses daily candles.
    pub Market,
);

impl ConfluenceScoringStrategy for DailyConfirmation {
    fn algorithm_id(&self) -> &str {
        "ema-daily-confirmation"
    }

    fn schedule(&self) -> Schedule {
        Schedule::every(self.0.frame)
    }

    fn position_sizes(&self) -> Vec<PositionSize> {
        vec![PositionSize::percentage(&self.0.universe.symbol, 100.0)]
    }

    fn data_sources(&self) -> Vec<DataSource> {
        // The first decision is after midnight, so fetch one extra day for alignment.
        let daily = DataSource::for_universe(self.0.universe.clone(), TimeFrame::Day)
            .identifier("daily")
            .warmup_window(3);
        vec![self.0.prices(60), daily]
    }

    fn indicator_configs(&self) -> Vec<IndicatorConfig> {
        vec![
            IndicatorConfig::new("ema")
                .data_source("prices")
                .execution(IndicatorExecution::Precompute)
                .calculate(|bars| {
                    let closes: Vec<_> = bars.iter().map(|bar| bar.close).collect();
                    Ok(IndicatorOutputs::from([(
                        "spread".into(),
                        ema_spread(&closes, 20, 50),
                    )]))
                }),
            IndicatorConfig::new("daily-trend")
                .data_source("daily")
                .minimum_history(2)
                .execution(IndicatorExecution::Precompute)
                .calculate(|bars| {
                    let mut change = vec![f64::NAN; bars.len()];
                    for i in 1..bars.len() {
                        change[i] = bars[i].close - bars[i - 1].close;
                    }
                    Ok(IndicatorOutputs::from([("change".into(), change)]))
                }),
        ]
    }

    fn confluence_cards(&self) -> Vec<ConfluenceScoreConfig> {
        let ema = IndicatorRule::new("ema", "spread").group_weight("trend", 1.0);
        let daily = IndicatorRule::new("daily-trend", "change").group_weight("trend", 1.0);
        vec![
            ConfluenceScoreConfig::new("confirmed")
                .side(SignalSide::OpenLong)
                .rule("ema", ema.clone().greater_than(0.0))
                .rule("daily", daily.clone().greater_than(0.0))
                .group_threshold("trend", 2.0),
            ConfluenceScoreConfig::new("lost-confirmation")
                .side(SignalSide::CloseLong)
                .rule("ema", ema.less_than_or_equal(0.0))
                .rule("daily", daily.less_than_or_equal(0.0))
                .group_threshold("trend", 1.0),
        ]
    }
}
