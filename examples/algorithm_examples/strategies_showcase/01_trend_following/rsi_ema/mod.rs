use std::collections::BTreeMap;

use quantrig_rs::app::{
    Comparison, ConfluenceScoreConfig, ConfluenceScoringStrategy, IndicatorConfig, IndicatorRule,
    LongRules, Result, SignalSide, StopLoss,
};

use super::indicators::{ema_spread, rsi};

fn rule(
    indicator_id: &str,
    output: &str,
    threshold: f64,
    comparison: Comparison,
    group: &str,
) -> Result<IndicatorRule> {
    IndicatorRule::new(
        indicator_id,
        output,
        threshold,
        comparison,
        BTreeMap::from([(group.to_owned(), 1.0)]),
    )
}

pub fn build() -> Result<ConfluenceScoringStrategy> {
    let indicators = IndicatorConfig::new("rsi-ema", 22, |bars| {
        let close: Vec<_> = bars.iter().map(|bar| bar.close).collect();
        Ok(BTreeMap::from([
            ("rsi".to_owned(), rsi(&close, 21)),
            ("ema-spread".to_owned(), ema_spread(&close, 1, 10)),
        ]))
    })?;

    let exit = ConfluenceScoreConfig::new(
        "overbought-or-downtrend",
        SignalSide::CloseLong,
        BTreeMap::from([
            (
                "overbought".to_owned(),
                rule(
                    "rsi-ema",
                    "rsi",
                    70.0,
                    Comparison::GreaterThanOrEqual,
                    "exit",
                )?,
            ),
            (
                "downtrend".to_owned(),
                rule("rsi-ema", "ema-spread", 0.0, Comparison::LessThan, "exit")?,
            ),
        ]),
        BTreeMap::from([("exit".to_owned(), 1.0)]),
    )?;
    let entry = ConfluenceScoreConfig::new(
        "oversold-uptrend",
        SignalSide::OpenLong,
        BTreeMap::from([
            (
                "oversold".to_owned(),
                rule("rsi-ema", "rsi", 30.0, Comparison::LessThan, "oversold")?,
            ),
            (
                "uptrend".to_owned(),
                rule(
                    "rsi-ema",
                    "ema-spread",
                    0.0,
                    Comparison::GreaterThan,
                    "uptrend",
                )?,
            ),
        ]),
        BTreeMap::from([("oversold".to_owned(), 1.0), ("uptrend".to_owned(), 1.0)]),
    )?;

    let strategy =
        ConfluenceScoringStrategy::new("rsi-ema", "BTC", vec![indicators], vec![exit, entry])?
            .with_position_fraction(0.25)?
            .with_long_rules(LongRules {
                take_profit: Some(0.12),
                stop_loss: Some(StopLoss::Fixed(0.06)),
                size_from_equity: true,
                ..LongRules::default()
            });
    Ok(strategy)
}
