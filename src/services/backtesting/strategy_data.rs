use crate::domain::{
    BacktestError, Result,
    models::{Bar, DataSource},
};
use crate::services::market_data::PreparedData;
use crate::strategies::{
    DecisionTrace, LongRules, ScalingRules, Signal, SignalIntent, Strategy, StrategyContext,
};

/// Bind one run's inputs without putting mutable data on a strategy or changing
/// the interface implemented by custom backtest engines.
pub(super) struct WithData<'a> {
    pub strategy: &'a dyn Strategy,
    pub data: &'a PreparedData,
}

impl Strategy for WithData<'_> {
    fn strategy_metadata(&self) -> serde_json::Map<String, serde_json::Value> {
        self.strategy.strategy_metadata()
    }
    fn fixed_amount(&self) -> Option<f64> {
        self.strategy.fixed_amount()
    }

    fn checkpoint_key(&self) -> String {
        format!(
            "{}:{}",
            self.strategy.checkpoint_key(),
            self.data.fingerprint()
        )
    }
    fn data_sources(&self) -> Vec<DataSource> {
        self.strategy.data_sources()
    }
    fn name(&self) -> &str {
        self.strategy.name()
    }
    fn validate_strategy(&self) -> Result<()> {
        self.strategy.validate_strategy()
    }
    fn position_fraction(&self) -> f64 {
        self.strategy.position_fraction()
    }
    fn long_rules(&self) -> LongRules {
        self.strategy.long_rules()
    }
    fn short_rules(&self) -> LongRules {
        self.strategy.short_rules()
    }
    fn scaling_rules(&self) -> Option<ScalingRules> {
        self.strategy.scaling_rules()
    }
    fn symbol(&self) -> Option<&str> {
        self.strategy.symbol()
    }
    fn decision_traces(&self) -> Vec<DecisionTrace> {
        self.strategy.decision_traces()
    }
    fn start_run(&self) {
        self.strategy.start_run()
    }
    fn uses_contextual_signals(&self) -> bool {
        self.strategy.uses_contextual_signals()
    }

    fn generate_signals(&self, bars: &[Bar]) -> Result<Vec<Signal>> {
        let last = bars.last().ok_or(BacktestError::NoData)?;
        self.strategy
            .generate_signals_with_data(bars, self.data.at(last.timestamp))
    }

    fn generate_intents(
        &self,
        bars: &[Bar],
        context: &StrategyContext,
    ) -> Result<Vec<SignalIntent>> {
        let last = bars.last().ok_or(BacktestError::NoData)?;
        self.strategy
            .generate_intents_with_data(bars, context, self.data.at(last.timestamp))
    }
}
