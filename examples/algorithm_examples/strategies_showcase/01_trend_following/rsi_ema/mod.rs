use quantrig_rs::app::{
    ConfluenceScoreConfig, ConfluenceScoringStrategy, DataSource, IndicatorConfig,
    IndicatorExecution, IndicatorOutputs, IndicatorRule, LongRules, PositionSize, Schedule,
    SignalSide, StopLoss,
};

use super::{
    Market,
    indicators::{ema_spread, rsi},
};

/// Opens long when RSI(21) is below 30 and the close is above EMA(10).
/// The exit card fires when RSI reaches 70 or the close falls below EMA(10).
#[derive(Default)]
pub struct RsiEmaStrategy {
    /// Selects the instrument and candle interval used by both indicators.
    pub market: Market,
}

impl ConfluenceScoringStrategy for RsiEmaStrategy {
    fn algorithm_id(&self) -> &str {
        "rsi-ema"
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
            take_profit: Some(0.12),
            stop_loss: Some(StopLoss::Fixed(0.06)),
            size_from_equity: true,
            ..LongRules::default()
        }
    }
    fn indicator_configs(&self) -> Vec<IndicatorConfig> {
        vec![
            IndicatorConfig::new("rsi-ema")
                .data_source("prices")
                .output_columns(["rsi", "ema-spread"])
                .minimum_history(22)
                .execution(IndicatorExecution::Precompute)
                .calculate(|bars| {
                    let close: Vec<_> = bars.iter().map(|bar| bar.close).collect();
                    Ok(IndicatorOutputs::from([
                        ("rsi".into(), rsi(&close, 21)),
                        ("ema-spread".into(), ema_spread(&close, 1, 10)),
                    ]))
                }),
        ]
    }
    fn confluence_cards(&self) -> Vec<ConfluenceScoreConfig> {
        let rule = |output| IndicatorRule::new("rsi-ema", output);
        vec![
            ConfluenceScoreConfig::new("overbought-or-downtrend")
                .side(SignalSide::CloseLong)
                .rule(
                    "overbought",
                    rule("rsi")
                        .greater_than_or_equal(70.0)
                        .group_weight("exit", 1.0),
                )
                .rule(
                    "downtrend",
                    rule("ema-spread").less_than(0.0).group_weight("exit", 1.0),
                )
                .group_threshold("exit", 1.0),
            ConfluenceScoreConfig::new("oversold-uptrend")
                .side(SignalSide::OpenLong)
                .rule(
                    "oversold",
                    rule("rsi").less_than(30.0).group_weight("oversold", 1.0),
                )
                .rule(
                    "uptrend",
                    rule("ema-spread")
                        .greater_than(0.0)
                        .group_weight("uptrend", 1.0),
                )
                .group_threshold("oversold", 1.0)
                .group_threshold("uptrend", 1.0),
        ]
    }
}
