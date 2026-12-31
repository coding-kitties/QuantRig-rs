use super::{
    Arc, BacktestError, Bar, ConfluenceScoreConfig, ConfluenceScoringEngine, DataSource,
    IndicatorConfig, IndicatorExecution, LongRules, Result, ScalingRules, Signal, Strategy,
};
use crate::domain::backtesting::Universe;
use crate::domain::models::TimeFrame;
use crate::services::market_data::PreparedData;

/// Evaluate on each close of the matching execution series.
#[derive(Clone, Copy, Debug)]
pub struct Schedule(TimeFrame);

impl Schedule {
    /// Select the execution series by candle interval, not by elapsed wall-clock time.
    pub fn every(frame: TimeFrame) -> Self {
        Self(frame)
    }
}

/// Base allocation for a position before applying cash and exposure limits.
#[derive(Clone, Debug)]
pub struct PositionSize {
    /// Base asset of the execution pair, such as `BTC` for BTC/EUR.
    symbol: String,
    /// Share of the sizing budget in percentage points, not a decimal fraction.
    percentage: f64,
    fixed_amount: Option<f64>,
}

impl PositionSize {
    /// Percent of the sizing budget, in (0, 100].
    pub fn percentage(symbol: impl Into<String>, percentage: f64) -> Self {
        Self {
            symbol: symbol.into(),
            percentage,
            fixed_amount: None,
        }
    }

    /// Allocate a fixed amount of quote currency, independent of equity changes.
    pub fn fixed(symbol: impl Into<String>, amount: f64) -> Self {
        Self {
            symbol: symbol.into(),
            percentage: 100.,
            fixed_amount: Some(amount),
        }
    }
}

/// Strategy authors own parameters and rules. Each run gets independent scoring,
/// delay state, indicator histories and decision traces.
pub trait ConfluenceScoringStrategy {
    /// User-defined description retained with a run and its checkpoint.
    fn metadata(&self) -> serde_json::Map<String, serde_json::Value> {
        Default::default()
    }

    /// Stable strategy name used in reports and order metadata.
    fn algorithm_id(&self) -> &str;
    /// Candle interval that drives decisions for the study instrument.
    fn schedule(&self) -> Schedule;
    /// Declare one matching execution series and any additional indicator inputs.
    fn data_sources(&self) -> Vec<DataSource>;
    /// The single-instrument engine expects one allocation for the study's base asset.
    fn position_sizes(&self) -> Vec<PositionSize>;
    /// Register named calculations, their inputs and minimum history requirements.
    fn indicator_configs(&self) -> Vec<IndicatorConfig>;
    /// Define the rules and score thresholds that qualify each trading action.
    fn confluence_cards(&self) -> Vec<ConfluenceScoreConfig>;
    /// Configure protective exits, sizing, cooldowns and exposure limits.
    fn long_rules(&self) -> LongRules {
        LongRules::default()
    }
    /// Override the short leg's risk or cooldown policy independently.
    fn short_rules(&self) -> LongRules {
        self.long_rules()
    }
    /// Configure staged entries and partial exits. Scale-in cards require these rules.
    fn scaling_rules(&self) -> Option<ScalingRules> {
        None
    }
}

impl<T: ConfluenceScoringStrategy> Strategy for T {
    fn name(&self) -> &str {
        self.algorithm_id()
    }
    fn data_sources(&self) -> Vec<DataSource> {
        ConfluenceScoringStrategy::data_sources(self)
    }
    fn confluence_definition(&self) -> Option<&dyn ConfluenceScoringStrategy> {
        Some(self)
    }

    fn generate_signals(&self, bars: &[Bar]) -> Result<Vec<Signal>> {
        let mut engine = ConfluenceScoringEngine::compile(self, None)?;
        engine.prepare(bars, None)?;
        engine.generate_signals(bars)
    }
}

impl ConfluenceScoringEngine {
    pub(crate) fn compile(
        definition: &dyn ConfluenceScoringStrategy,
        universe: Option<&Universe>,
    ) -> Result<Self> {
        let sizes = definition.position_sizes();
        let [size] = sizes.as_slice() else {
            return Err(BacktestError::InvalidInput(
                "single-instrument execution requires one position size",
            ));
        };
        let frame = definition.schedule().0;
        let mut sources = definition.data_sources();
        let mut matches = sources.iter().enumerate().filter(|(_, source)| {
            source.time_frame() == Some(frame)
                && source.universe.symbol == size.symbol
                && universe.is_none_or(|u| *u == source.universe)
        });
        let Some((primary, _)) = matches.next() else {
            return Err(BacktestError::InvalidInput(
                "schedule requires a matching OHLCV source for the study and position symbol",
            ));
        };
        if matches.next().is_some() {
            return Err(BacktestError::InvalidInput(
                "ambiguous execution source for schedule",
            ));
        }
        sources.swap(0, primary);
        for source in &sources {
            if source.time_frame().is_some()
                && (source.universe.symbol.trim().is_empty()
                    || source.universe.market.trim().is_empty()
                    || source.universe.trading_symbol.trim().is_empty()
                    || source.universe.trading_symbol.contains('/'))
            {
                return Err(BacktestError::InvalidInput(
                    "OHLCV requires a market and base/quote pair",
                ));
            }
        }
        let indicators = definition.indicator_configs();
        for indicator in &indicators {
            if let Some(id) = &indicator.source {
                if !sources
                    .iter()
                    .any(|s| s.identifier == *id && s.time_frame().is_some())
                {
                    return Err(BacktestError::InvalidInput(
                        "unknown OHLCV indicator source",
                    ));
                }
                if *id != sources[0].identifier
                    && indicator.execution != IndicatorExecution::Precompute
                {
                    return Err(BacktestError::InvalidInput(
                        "secondary indicators require precomputation",
                    ));
                }
            }
        }
        let mut engine = Self::new(
            definition.algorithm_id(),
            &size.symbol,
            indicators,
            definition.confluence_cards(),
        )?
        .with_position_fraction(size.percentage / 100.0)?
        .with_long_rules(definition.long_rules());
        if let Some(rules) = definition.scaling_rules() {
            engine = engine.with_scaling_rules(rules)?;
        }
        engine.sources = sources;
        engine.short_rules = Some(definition.short_rules());
        engine.metadata = definition.metadata();
        engine.fixed_amount = size.fixed_amount;
        engine.validate_strategy()?;
        Ok(engine)
    }

    pub(crate) fn execution_source(&self) -> &DataSource {
        &self.sources[0]
    }

    pub(crate) fn prepare(&mut self, bars: &[Bar], inputs: Option<&PreparedData>) -> Result<()> {
        for config in &self.indicators {
            if config.execution != IndicatorExecution::Precompute {
                continue;
            }
            let secondary = config
                .source
                .as_ref()
                .filter(|id| **id != self.execution_source().identifier);
            let outputs = if let Some(id) = secondary {
                let history = inputs
                    .ok_or(BacktestError::InvalidInput(
                        "secondary indicators require indexed data",
                    ))?
                    .execution_data(id)?
                    .history();
                let mut outputs = config.evaluate(history)?;
                // Align by close time, never by row number across different timeframes.
                for series in outputs.values_mut() {
                    *series = bars
                        .iter()
                        .map(|bar| {
                            let count =
                                history.partition_point(|row| row.timestamp <= bar.timestamp);
                            if count < config.minimum_history {
                                f64::NAN
                            } else {
                                series[count - 1]
                            }
                        })
                        .collect();
                }
                outputs
            } else {
                config.evaluate(bars)?
            };
            self.precomputed
                .insert(config.id.clone(), Arc::new(outputs));
        }
        Ok(())
    }
}
