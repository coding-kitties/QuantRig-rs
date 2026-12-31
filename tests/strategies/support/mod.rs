use quantrig_rs::app::{
    Comparison, ConfluenceScoreConfig, IndicatorConfig, IndicatorRule, SignalSide,
};
use std::collections::BTreeMap;
pub fn indicator() -> IndicatorConfig {
    IndicatorConfig::from_parts("close", 1, |bars| {
        Ok(BTreeMap::from([(
            "value".to_owned(),
            bars.iter().map(|bar| bar.close).collect(),
        )]))
    })
    .unwrap()
}

pub fn card(
    id: &str,
    side: SignalSide,
    threshold: f64,
    comparison: Comparison,
) -> ConfluenceScoreConfig {
    let rule = IndicatorRule::from_parts(
        "close",
        "value",
        threshold,
        comparison,
        BTreeMap::from([("primary".to_owned(), 1.0)]),
    )
    .unwrap();
    let rules = BTreeMap::from([("trigger".to_owned(), rule)]);
    let thresholds = BTreeMap::from([("primary".to_owned(), 1.0)]);
    if side == SignalSide::ScaleIn {
        ConfluenceScoreConfig::scale_in(id, 0, rules, thresholds).unwrap()
    } else {
        ConfluenceScoreConfig::from_parts(id, side, rules, thresholds).unwrap()
    }
}
