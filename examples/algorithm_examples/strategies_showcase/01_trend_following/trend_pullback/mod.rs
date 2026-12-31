use quantrig_rs::app::{
    Bar, ConfluenceScoreConfig, ConfluenceScoringStrategy, DataSource, IndicatorConfig,
    IndicatorExecution, IndicatorOutputs, IndicatorRule, LongRules, PositionSize, Result, Schedule,
    SignalSide, StopLoss,
};

use super::{
    Market,
    indicators::{atr_percent, ema_spread, lower_band_distance, macd_histogram, rsi},
};

/// Looks for a rebound in an uptrend. Entry requires positive EMA spread and
/// MACD histogram, RSI below 70, ATR at most 4% of price, and a bullish crossover.
#[derive(Default)]
pub struct TrendPullbackStrategy {
    /// Selects the instrument and candle interval shared by all pullback indicators.
    pub market: Market,
}

fn prepare(bars: &[Bar]) -> Result<IndicatorOutputs> {
    let close: Vec<_> = bars.iter().map(|bar| bar.close).collect();
    let spread = ema_spread(&close, 8, 21);
    let macd = macd_histogram(&close);
    let rsi = rsi(&close, 14);
    let band_distance = lower_band_distance(&close);
    let cross_above = |values: &[f64], level: f64| {
        let mut crossed = vec![0.0; values.len()];
        for index in 1..values.len() {
            crossed[index] = f64::from(values[index] > level && values[index - 1] <= level);
        }
        crossed
    };
    Ok(IndicatorOutputs::from([
        ("spread-cross".into(), cross_above(&spread, 0.0)),
        ("macd-cross".into(), cross_above(&macd, 0.0)),
        ("rsi-cross".into(), cross_above(&rsi, 50.0)),
        ("band-cross".into(), cross_above(&band_distance, 0.0)),
        ("spread".into(), spread),
        ("macd".into(), macd),
        ("rsi".into(), rsi),
        ("atr-percent".into(), atr_percent(bars)),
        ("band-distance".into(), band_distance),
    ]))
}

impl ConfluenceScoringStrategy for TrendPullbackStrategy {
    fn algorithm_id(&self) -> &str {
        "trend-pullback"
    }
    fn schedule(&self) -> Schedule {
        Schedule::every(self.market.frame)
    }
    fn data_sources(&self) -> Vec<DataSource> {
        vec![self.market.prices(60)]
    }
    fn position_sizes(&self) -> Vec<PositionSize> {
        vec![PositionSize::percentage(&self.market.universe.symbol, 25.0)]
    }
    fn long_rules(&self) -> LongRules {
        LongRules {
            take_profit: Some(0.03),
            stop_loss: Some(StopLoss::Trailing(0.02)),
            entry_cooldown_bars: 3,
            exit_cooldown_bars: 0,
            max_exposure: Some(0.50),
            size_from_equity: true,
        }
    }
    fn indicator_configs(&self) -> Vec<IndicatorConfig> {
        vec![
            IndicatorConfig::new("trend-pullback")
                .data_source("prices")
                .minimum_history(36)
                .execution(IndicatorExecution::Precompute)
                .calculate(prepare),
        ]
    }
    fn confluence_cards(&self) -> Vec<ConfluenceScoreConfig> {
        let rule = |output| IndicatorRule::new("trend-pullback", output);
        let exit = ConfluenceScoreConfig::new("trend-exit")
            .side(SignalSide::CloseLong)
            .rule(
                "overbought",
                rule("rsi")
                    .greater_than_or_equal(70.0)
                    .group_weight("exit", 1.0),
            )
            .rule(
                "negative-macd",
                rule("macd").less_than(0.0).group_weight("exit", 1.0),
            )
            .rule(
                "negative-spread",
                rule("spread").less_than(0.0).group_weight("exit", 1.0),
            )
            .group_threshold("exit", 1.0);
        let mut entry = ConfluenceScoreConfig::new("trend-pullback-entry")
            .side(SignalSide::OpenLong)
            .rule(
                "uptrend",
                rule("spread")
                    .greater_than(0.0)
                    .group_weight("uptrend", 1.0),
            )
            .rule(
                "positive-macd",
                rule("macd")
                    .greater_than(0.0)
                    .group_weight("positive-macd", 1.0),
            )
            .rule(
                "not-overbought",
                rule("rsi")
                    .less_than(70.0)
                    .group_weight("not-overbought", 1.0),
            )
            .rule(
                "atr-limit",
                rule("atr-percent")
                    .less_than_or_equal(4.0)
                    .group_weight("atr-limit", 1.0),
            )
            .group_threshold("uptrend", 1.0)
            .group_threshold("positive-macd", 1.0)
            .group_threshold("not-overbought", 1.0)
            .group_threshold("atr-limit", 1.0)
            .group_threshold("setup", 1.0);
        for output in ["spread-cross", "macd-cross", "rsi-cross", "band-cross"] {
            entry = entry.rule(
                output,
                rule(output).greater_than(0.0).group_weight("setup", 1.0),
            );
        }
        vec![exit, entry]
    }
}
