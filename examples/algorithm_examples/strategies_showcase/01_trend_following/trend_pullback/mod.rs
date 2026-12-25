use std::collections::BTreeMap;

use quantrig_rs::app::{
    Comparison, ConfluenceScoreConfig, ConfluenceScoringStrategy, IndicatorConfig, IndicatorRule,
    LongRules, Result, SignalSide, StopLoss,
};

use super::indicators::{atr_percent, ema_spread, lower_band_distance, macd_histogram, rsi};

fn rule(
    output: &str,
    threshold: f64,
    comparison: Comparison,
    group: &str,
) -> Result<IndicatorRule> {
    IndicatorRule::new(
        "trend-pullback",
        output,
        threshold,
        comparison,
        BTreeMap::from([(group.to_owned(), 1.0)]),
    )
}

pub fn build() -> Result<ConfluenceScoringStrategy> {
    let indicators = IndicatorConfig::new("trend-pullback", 36, |bars| {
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
        Ok(BTreeMap::from([
            ("spread".to_owned(), spread.clone()),
            ("macd".to_owned(), macd.clone()),
            ("rsi".to_owned(), rsi.clone()),
            ("atr-percent".to_owned(), atr_percent(bars)),
            ("band-distance".to_owned(), band_distance.clone()),
            ("spread-cross".to_owned(), cross_above(&spread, 0.0)),
            ("macd-cross".to_owned(), cross_above(&macd, 0.0)),
            ("rsi-cross".to_owned(), cross_above(&rsi, 50.0)),
            ("band-cross".to_owned(), cross_above(&band_distance, 0.0)),
        ]))
    })?;

    let exit = ConfluenceScoreConfig::new(
        "trend-exit",
        SignalSide::CloseLong,
        BTreeMap::from([
            (
                "overbought".to_owned(),
                rule("rsi", 70.0, Comparison::GreaterThanOrEqual, "exit")?,
            ),
            (
                "negative-macd".to_owned(),
                rule("macd", 0.0, Comparison::LessThan, "exit")?,
            ),
            (
                "negative-spread".to_owned(),
                rule("spread", 0.0, Comparison::LessThan, "exit")?,
            ),
        ]),
        BTreeMap::from([("exit".to_owned(), 1.0)]),
    )?;
    let entry = ConfluenceScoreConfig::new(
        "trend-pullback-entry",
        SignalSide::OpenLong,
        BTreeMap::from([
            (
                "uptrend".to_owned(),
                rule("spread", 0.0, Comparison::GreaterThan, "uptrend")?,
            ),
            (
                "positive-macd".to_owned(),
                rule("macd", 0.0, Comparison::GreaterThan, "positive-macd")?,
            ),
            (
                "not-overbought".to_owned(),
                rule("rsi", 70.0, Comparison::LessThan, "not-overbought")?,
            ),
            (
                "atr-limit".to_owned(),
                rule("atr-percent", 4.0, Comparison::LessThanOrEqual, "atr-limit")?,
            ),
            (
                "spread-cross".to_owned(),
                rule("spread-cross", 1.0, Comparison::GreaterThanOrEqual, "setup")?,
            ),
            (
                "macd-cross".to_owned(),
                rule("macd-cross", 1.0, Comparison::GreaterThanOrEqual, "setup")?,
            ),
            (
                "rsi-cross".to_owned(),
                rule("rsi-cross", 1.0, Comparison::GreaterThanOrEqual, "setup")?,
            ),
            (
                "band-cross".to_owned(),
                rule("band-cross", 1.0, Comparison::GreaterThanOrEqual, "setup")?,
            ),
        ]),
        BTreeMap::from([
            ("uptrend".to_owned(), 1.0),
            ("positive-macd".to_owned(), 1.0),
            ("not-overbought".to_owned(), 1.0),
            ("atr-limit".to_owned(), 1.0),
            ("setup".to_owned(), 1.0),
        ]),
    )?;

    let strategy = ConfluenceScoringStrategy::new(
        "trend-pullback",
        "BTC",
        vec![indicators],
        vec![exit, entry],
    )?
    .with_position_fraction(0.25)?
    .with_long_rules(LongRules {
        take_profit: Some(0.03),
        stop_loss: Some(StopLoss::Trailing(0.02)),
        entry_cooldown_bars: 3,
        max_exposure: Some(0.50),
        size_from_equity: true,
    });
    Ok(strategy)
}
