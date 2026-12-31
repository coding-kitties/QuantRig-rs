//! Strategy hooks, order intents, and risk and sizing configuration.

pub mod confluence_scoring;

pub use confluence_scoring::{
    Comparison, ConfluenceScoreConfig, ConfluenceScoringEngine, ConfluenceScoringStrategy,
    DelayMode, GroupAggregation, IndicatorConfig, IndicatorExecution, IndicatorOutputs,
    IndicatorRule, LookbackScope, PositionSize, ReadinessPolicy, Schedule, ScoreExpression,
};

use crate::domain::models::DataSource;
use crate::domain::{Result, models::Bar};
use crate::services::market_data::StrategyData;

/// A batch strategy's action for a bar, including `Hold` for no action.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Signal {
    #[default]
    Hold,
    OpenLong,
    CloseLong,
    ScaleIn,
    ScaleOut,
    OpenShort,
    CloseShort,
}

/// An actionable order direction; no action is represented by no intent.
#[derive(
    serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord,
)]
pub enum SignalSide {
    OpenLong,
    CloseLong,
    ScaleIn,
    ScaleOut,
    OpenShort,
    CloseShort,
}

/// A request to trade at the current bar. An engine can decline to fill it.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct SignalIntent {
    pub symbol: String,
    pub side: SignalSide,
    /// Identifier of the strategy or rule that proposed the trade.
    pub source: String,
    /// Zero-based stage for adding to an existing long position.
    pub scale_in_stage: Option<usize>,
    /// Portion of the current long position to sell for a `ScaleOut` intent.
    pub scale_out_fraction: Option<f64>,
    pub decision_trace: Option<DecisionTrace>,
}

/// Explains how a score card reached, or skipped, a decision on one bar.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct DecisionTrace {
    pub card_name: String,
    /// Whether enough indicator information was available to decide.
    pub ready: bool,
    /// Whether the card qualified, including any card-level delay.
    pub passed: bool,
    /// Whether all configured normal-path group thresholds were met.
    pub normal_path: bool,
    /// Whether the alternative qualification expression matched.
    pub override_path: bool,
    pub requirements_passed: bool,
    pub veto_triggered: bool,
    /// Sum of the reported group scores, not a separate threshold.
    pub score: f64,
    pub groups: Vec<GroupScore>,
    pub rules: Vec<RuleDecision>,
    pub gates: Vec<GateDecision>,
    pub indicators: Vec<IndicatorValue>,
    /// Optional reason code, such as why position state caused a card to be skipped.
    pub signal_reason: Option<String>,
}

/// Scoring summary for one group within a card.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct GroupScore {
    pub name: String,
    pub matches: usize,
    pub score: f64,
    pub threshold: Option<f64>,
    /// Whether the group met its threshold, or has no threshold to meet.
    pub passed: bool,
}

/// A rule's contribution to one scoring group.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct RuleDecision {
    pub name: String,
    pub group: String,
    pub matched: bool,
    /// Awarded points; a matched rule can score zero in a max-aggregated group.
    pub points: f64,
}

/// Evaluation of a named requirement or veto expression.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct GateDecision {
    pub name: String,
    pub category: String,
    pub matched: bool,
}

/// Snapshot of a named indicator output at the evaluated bar.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct IndicatorValue {
    pub indicator: String,
    pub output: String,
    /// The observed value, or `None` if it was absent or non-finite.
    pub value: Option<f64>,
}

/// Bar-aligned mask of when a configured action qualifies, independent of fills.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignalSeries {
    pub symbol: String,
    pub side: SignalSide,
    pub source: String,
    pub values: Vec<bool>,
    pub scale_in_stage: Option<usize>,
}

/// Supplies batch signals or position-aware intents to a backtest engine.
pub trait Strategy {
    fn strategy_metadata(&self) -> serde_json::Map<String, serde_json::Value> {
        Default::default()
    }
    fn fixed_amount(&self) -> Option<f64> {
        None
    }

    /// Include parameters and code revisions here when reusing a name for different logic.
    fn checkpoint_key(&self) -> String {
        self.name().to_owned()
    }

    /// Declarative strategies are compiled once per run, before data is fetched.
    fn confluence_definition(&self) -> Option<&dyn ConfluenceScoringStrategy> {
        None
    }

    /// Historical inputs in addition to the single execution instrument.
    fn data_sources(&self) -> Vec<DataSource> {
        Vec::new()
    }

    /// In a vector run, use `data.at(bar.timestamp)` for each signal. Event runs
    /// additionally cap all reads at the last bar visible to the engine.
    fn generate_signals_with_data(
        &self,
        bars: &[Bar],
        _data: StrategyData<'_>,
    ) -> Result<Vec<Signal>> {
        self.generate_signals(bars)
    }

    /// Contextual strategies receive only observations available at this decision.
    fn generate_intents_with_data(
        &self,
        bars: &[Bar],
        context: &StrategyContext,
        _data: StrategyData<'_>,
    ) -> Result<Vec<SignalIntent>> {
        self.generate_intents(bars, context)
    }

    /// Returns the strategy label used in results and default intent sources.
    fn name(&self) -> &str;

    /// Checks strategy-specific configuration before execution; returns `Ok(())`
    /// by default.
    fn validate_strategy(&self) -> Result<()> {
        Ok(())
    }

    /// Returns the base sizing fraction, defaulting to `1.0`.
    ///
    /// The vector engine applies it to initial capital or current equity
    /// according to the risk rules, then applies cash and exposure limits.
    fn position_fraction(&self) -> f64 {
        1.0
    }

    /// Returns exit, exposure, and sizing rules; optional controls are unset by default.
    fn long_rules(&self) -> LongRules {
        LongRules::default()
    }

    /// Short entries and protective thresholds default to the long policy.
    fn short_rules(&self) -> LongRules {
        self.long_rules()
    }

    /// Returns optional staged-position rules; `None` by default.
    fn scaling_rules(&self) -> Option<ScalingRules> {
        None
    }

    /// Returns the required study symbol, or `None` to accept any symbol.
    fn symbol(&self) -> Option<&str> {
        None
    }

    /// Returns the recorded decisions for this run; empty by default.
    fn decision_traces(&self) -> Vec<DecisionTrace> {
        Vec::new()
    }

    /// Resets strategy state before a new run; a no-op for stateless strategies.
    fn start_run(&self) {}

    /// Returns one signal per bar in `bars`, including any warm-up bars.
    ///
    /// `bars` are in chronological order. Each signal must use only information
    /// available through its own bar.
    ///
    /// # Errors
    /// Returns an error if the strategy cannot generate a valid signal series.
    fn generate_signals(&self, bars: &[Bar]) -> Result<Vec<Signal>>;

    /// Returns `true` to request position-aware intents instead of batch signals.
    /// The event engine calls batch strategies with only the history seen so far.
    fn uses_contextual_signals(&self) -> bool {
        false
    }

    /// Generates intents for the latest bar, once per traded bar.
    ///
    /// # Arguments
    /// - `bars`: Chronological history through the current bar, inclusive.
    /// - `context`: Position state before acting on the returned intents.
    ///   In the event engine, this includes any earlier intent filled at this close.
    ///
    /// # Returns
    /// Zero or more proposed actions. The default converts the last batch
    /// signal into one intent, or returns an empty list for `Hold` or no signal.
    ///
    /// # Errors
    /// Returns an error if signal or intent generation fails.
    fn generate_intents(
        &self,
        bars: &[Bar],
        context: &StrategyContext,
    ) -> Result<Vec<SignalIntent>> {
        let Some(signal) = self.generate_signals(bars)?.last().copied() else {
            return Ok(Vec::new());
        };
        let side = match signal {
            Signal::Hold => return Ok(Vec::new()),
            Signal::OpenLong => SignalSide::OpenLong,
            Signal::CloseLong => SignalSide::CloseLong,
            Signal::ScaleIn => SignalSide::ScaleIn,
            Signal::ScaleOut => SignalSide::ScaleOut,
            Signal::OpenShort => SignalSide::OpenShort,
            Signal::CloseShort => SignalSide::CloseShort,
        };
        Ok(vec![SignalIntent {
            symbol: context.symbol.clone(),
            side,
            source: self.name().to_owned(),
            scale_in_stage: None,
            scale_out_fraction: None,
            decision_trace: None,
        }])
    }
}

/// A snapshot of the engine's position state before acting on the current bar.
#[derive(Clone, Debug, Default)]
pub struct StrategyContext {
    /// Let the simulator resolve reversals, hedges and rejected entries.
    pub evaluate_entry_signals: bool,
    pub symbol: String,
    /// Zero-based index into the full bar history, including warm-up.
    pub bar_index: usize,
    pub long_units: f64,
    pub short_units: f64,
    /// Full-history index of the first fill for the current long position.
    pub long_opened_at: Option<usize>,
    /// Full-history index of the first fill for the current short position.
    pub short_opened_at: Option<usize>,
    /// Successful entries into the current long position, including its opening fill.
    pub long_entry_count: usize,
    pub short_entry_count: usize,
    /// Successful partial exits from the current position.
    pub scale_out_count: usize,
}

/// Sizing and timing controls for positions entered or reduced in stages.
#[derive(Clone, Debug)]
pub struct ScalingRules {
    /// Maximum entries into a position, including the opening fill.
    pub max_entries: usize,
    /// Portion of the base sizing budget used to open a long.
    pub initial_entry_fraction: f64,
    /// Portions of the base sizing budget used for successive long additions.
    pub scale_in_fractions: Vec<f64>,
    /// Portions of the remaining long units used for successive reductions.
    pub scale_out_fractions: Vec<f64>,
    /// Minimum bars after the last fill before a cooldown-gated action.
    pub cooldown_bars: usize,
    /// Cap on total exposure after adding, as a fraction of current equity.
    pub max_position_fraction: Option<f64>,
}

impl ScalingRules {
    /// Returns the entry-budget fraction for zero-based `stage`.
    ///
    /// Stages past the schedule reuse its last fraction; an empty schedule returns `1.0`.
    pub fn scale_in_fraction(&self, stage: usize) -> f64 {
        self.scale_in_fractions
            .get(stage)
            .or_else(|| self.scale_in_fractions.last())
            .copied()
            .unwrap_or(1.0)
    }

    /// Returns the fraction of remaining units to sell at zero-based `stage`.
    ///
    /// Stages past the schedule reuse its last fraction; an empty schedule returns `0.5`.
    pub fn scale_out_fraction(&self, stage: usize) -> f64 {
        self.scale_out_fractions
            .get(stage)
            .or_else(|| self.scale_out_fractions.last())
            .copied()
            .unwrap_or(0.5)
    }
}

/// Exit, sizing, and exposure controls. The vector engine applies these to
/// both long and short positions despite the type's name.
#[derive(Clone, Copy, Debug, Default)]
pub struct LongRules {
    /// Minimum bars from opening this leg to a discretionary close. Protective orders bypass it.
    pub exit_cooldown_bars: usize,
    /// Gain relative to the entry close, expressed as a fraction.
    pub take_profit: Option<f64>,
    /// Optional adverse price move that triggers a full close.
    pub stop_loss: Option<StopLoss>,
    /// Minimum bars since the last fill before an entry, addition, or partial exit.
    pub entry_cooldown_bars: usize,
    /// Limit the new order's budget to this fraction of available cash.
    pub max_exposure: Option<f64>,
    /// Use current equity rather than initial capital to calculate entry size.
    pub size_from_equity: bool,
}

/// A fractional loss limit measured against a reference close.
#[derive(Clone, Copy, Debug)]
pub enum StopLoss {
    /// Uses the opening fill's close as the reference.
    Fixed(f64),
    /// Uses the most favorable close since entry (highest for longs, lowest for shorts).
    Trailing(f64),
}
