use quantrig_rs::app::{
    BacktestError, Bar, ConfluenceScoreConfig, ConfluenceScoringStrategy, DataSource,
    IndicatorConfig, IndicatorExecution, IndicatorOutputs, IndicatorRule, PositionSize, Result,
    Schedule, SignalSide,
};

use super::{Market, indicators::ema_spread};

pub struct EmaCrossoverStrategy {
    pub market: Market,
    pub fast_period: usize,
    pub slow_period: usize,
}

impl Default for EmaCrossoverStrategy {
    fn default() -> Self {
        Self {
            market: Market::default(),
            fast_period: 20,
            slow_period: 50,
        }
    }
}

impl EmaCrossoverStrategy {
    fn prepare(&self) -> impl Fn(&[Bar]) -> Result<IndicatorOutputs> + 'static {
        let (fast, slow) = (self.fast_period, self.slow_period);
        move |bars| {
            if fast == 0 || fast >= slow {
                return Err(BacktestError::InvalidInput(
                    "expected 0 < fast EMA < slow EMA",
                ));
            }
            let close: Vec<_> = bars.iter().map(|bar| bar.close).collect();
            let spread = ema_spread(&close, fast, slow);
            let mut above = vec![0.0; bars.len()];
            let mut below = vec![0.0; bars.len()];
            for index in 1..bars.len() {
                above[index] = f64::from(spread[index - 1] < 0.0 && spread[index] > 0.0);
                below[index] = f64::from(spread[index - 1] > 0.0 && spread[index] < 0.0);
            }
            Ok(IndicatorOutputs::from([
                ("crossed-above".into(), above),
                ("crossed-below".into(), below),
            ]))
        }
    }
}

impl ConfluenceScoringStrategy for EmaCrossoverStrategy {
    fn algorithm_id(&self) -> &str {
        "ema-crossover"
    }
    fn schedule(&self) -> Schedule {
        Schedule::every(self.market.frame)
    }
    fn data_sources(&self) -> Vec<DataSource> {
        vec![self.market.prices(self.slow_period.saturating_add(10))]
    }
    fn position_sizes(&self) -> Vec<PositionSize> {
        vec![PositionSize::percentage(&self.market.universe.symbol, 20.0)]
    }
    fn indicator_configs(&self) -> Vec<IndicatorConfig> {
        vec![
            IndicatorConfig::new("ema-crossovers")
                .data_source("prices")
                .calculate(self.prepare())
                .output_columns(["crossed-above", "crossed-below"])
                .minimum_history(self.slow_period.saturating_add(1))
                .execution(IndicatorExecution::Precompute),
        ]
    }
    fn confluence_cards(&self) -> Vec<ConfluenceScoreConfig> {
        let card = |id, side, output| {
            ConfluenceScoreConfig::new(id)
                .side(side)
                .rule(
                    "cross",
                    IndicatorRule::new("ema-crossovers", output)
                        .greater_than(0.0)
                        .group_weight("crossover", 1.0),
                )
                .group_threshold("crossover", 1.0)
        };
        vec![
            card("bearish-crossover", SignalSide::CloseLong, "crossed-below"),
            card("bullish-crossover", SignalSide::OpenLong, "crossed-above"),
        ]
    }
}
