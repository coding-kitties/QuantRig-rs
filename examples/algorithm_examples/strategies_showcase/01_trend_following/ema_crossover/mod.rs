use std::collections::BTreeMap;

use quantrig_rs::app::{
    Comparison, ConfluenceScoreConfig, ConfluenceScoringStrategy, IndicatorConfig, IndicatorRule,
    Result, SignalSide,
};

use super::indicators::ema_spread;

pub fn build() -> Result<ConfluenceScoringStrategy> {
    let crossovers = IndicatorConfig::new("ema-crossovers", 51, |bars| {
        let close: Vec<_> = bars.iter().map(|bar| bar.close).collect();
        let spread = ema_spread(&close, 20, 50);
        let mut crossed_above = vec![0.0; bars.len()];
        let mut crossed_below = vec![0.0; bars.len()];
        for index in 1..bars.len() {
            crossed_above[index] = f64::from(spread[index - 1] < 0.0 && spread[index] > 0.0);
            crossed_below[index] = f64::from(spread[index - 1] > 0.0 && spread[index] < 0.0);
        }
        Ok(BTreeMap::from([
            ("crossed-above".to_owned(), crossed_above),
            ("crossed-below".to_owned(), crossed_below),
        ]))
    })?;

    let card = |id, side, output| {
        let rule = IndicatorRule::new(
            "ema-crossovers",
            output,
            1.0,
            Comparison::GreaterThanOrEqual,
            BTreeMap::from([("crossover".to_owned(), 1.0)]),
        )?;
        ConfluenceScoreConfig::new(
            id,
            side,
            BTreeMap::from([("cross".to_owned(), rule)]),
            BTreeMap::from([("crossover".to_owned(), 1.0)]),
        )
    };

    let strategy = ConfluenceScoringStrategy::new(
        "ema-crossover",
        "BTC",
        vec![crossovers],
        vec![
            card("bearish-crossover", SignalSide::CloseLong, "crossed-below")?,
            card("bullish-crossover", SignalSide::OpenLong, "crossed-above")?,
        ],
    )?;
    strategy.with_position_fraction(0.20)
}
