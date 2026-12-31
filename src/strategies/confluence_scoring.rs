//! Scores named indicator rules and turns qualifying score cards into trade intents.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::Arc,
};

use super::{
    DecisionTrace, GateDecision, GroupScore, IndicatorValue, LongRules, RuleDecision, ScalingRules,
    Signal, SignalIntent, SignalSeries, SignalSide, Strategy, StrategyContext,
};
use crate::domain::{
    BacktestError, Result,
    models::{Bar, DataSource},
};

/// Named output series from one indicator, each aligned one-to-one with the input bars.
pub type IndicatorOutputs = BTreeMap<String, Vec<f64>>;
type IndicatorCalculator = dyn Fn(&[Bar]) -> Result<IndicatorOutputs> + Send + Sync + 'static;
type IndicatorValues = BTreeMap<String, Arc<IndicatorOutputs>>;

mod definition;
pub use definition::{ConfluenceScoringStrategy, PositionSize, Schedule};

/// Precomputed callbacks must be causal: each row may use only its own prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndicatorExecution {
    Precompute,
    PerBar,
}

/// A named indicator calculator and its minimum warm-up requirement.
#[derive(Clone)]
pub struct IndicatorConfig {
    pub id: String,
    /// Earliest number of observed bars at which a rule may use the outputs.
    pub minimum_history: usize,
    calculate: Option<Arc<IndicatorCalculator>>,
    source: Option<String>,
    columns: Vec<String>,
    execution: IndicatorExecution,
}

impl IndicatorConfig {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            minimum_history: 1,
            calculate: None,
            source: None,
            columns: Vec::new(),
            execution: IndicatorExecution::PerBar,
        }
    }

    pub fn data_source(mut self, id: impl Into<String>) -> Self {
        self.source = Some(id.into());
        self
    }

    pub fn calculate(
        mut self,
        callback: impl Fn(&[Bar]) -> Result<IndicatorOutputs> + Send + Sync + 'static,
    ) -> Self {
        self.calculate = Some(Arc::new(callback));
        self
    }

    pub fn output_columns(mut self, columns: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.columns = columns.into_iter().map(Into::into).collect();
        self
    }

    pub fn minimum_history(mut self, count: usize) -> Self {
        self.minimum_history = count;
        self
    }

    pub fn execution(mut self, execution: IndicatorExecution) -> Self {
        self.execution = execution;
        self
    }

    /// Registers a calculator under `id`.
    ///
    /// # Arguments
    /// - `id`: Identifier used by rules to reference this indicator.
    /// - `minimum_history`: Positive number of bars required before rules can
    ///   match; the calculator can still be called on shorter histories.
    /// - `calculate`: Callback that receives chronological bars and returns
    ///   named series of the same length. Each value should depend only on
    ///   bars through its own index. Use non-finite values for unavailable data.
    ///
    /// # Returns
    /// A configuration that stores the callback for later evaluation.
    ///
    /// # Errors
    /// Rejects a blank identifier or zero minimum history. Output names and
    /// lengths are checked later when the callback runs.
    pub fn from_parts(
        id: impl Into<String>,
        minimum_history: usize,
        calculate: impl Fn(&[Bar]) -> Result<IndicatorOutputs> + Send + Sync + 'static,
    ) -> Result<Self> {
        let id = id.into();
        if id.trim().is_empty() || minimum_history == 0 {
            return Err(BacktestError::InvalidInput(
                "indicator id and minimum history must be non-empty",
            ));
        }
        Ok(Self::new(id)
            .minimum_history(minimum_history)
            .calculate(calculate))
    }

    fn evaluate(&self, bars: &[Bar]) -> Result<IndicatorOutputs> {
        let calculate = self
            .calculate
            .as_ref()
            .ok_or(BacktestError::InvalidInput("missing indicator calculator"))?;
        let outputs = calculate(bars)?;
        if outputs.is_empty()
            || self.columns.iter().any(|name| !outputs.contains_key(name))
            || outputs
                .iter()
                .any(|(name, values)| name.trim().is_empty() || values.len() != bars.len())
        {
            return Err(BacktestError::InvalidInput(
                "indicator outputs must be named and aligned with bars",
            ));
        }
        Ok(outputs)
    }
}

impl fmt::Debug for IndicatorConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IndicatorConfig")
            .field("id", &self.id)
            .field("minimum_history", &self.minimum_history)
            .field("source", &self.source)
            .field("columns", &self.columns)
            .field("execution", &self.execution)
            .finish_non_exhaustive()
    }
}

/// Direct comparison of an indicator value against a rule's threshold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comparison {
    LessThanOrEqual,
    GreaterThanOrEqual,
    LessThan,
    GreaterThan,
    Equal,
    NotEqual,
}

impl Comparison {
    fn matches(self, value: f64, threshold: f64) -> bool {
        match self {
            Self::LessThanOrEqual => value <= threshold,
            Self::GreaterThanOrEqual => value >= threshold,
            Self::LessThan => value < threshold,
            Self::GreaterThan => value > threshold,
            Self::Equal => value == threshold,
            Self::NotEqual => value != threshold,
        }
    }
}

/// Determines how far back a rule is allowed to look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookbackScope {
    /// May use any bar in the supplied history, including warm-up bars.
    Market,
    /// Uses only bars from the opening fill onward; supported on close cards.
    Position,
}

/// Controls what happens if a pending trigger stops matching during its delay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelayMode {
    /// Resets the delay on a non-matching evaluation.
    Continuous,
    /// Keeps counting after the first match and checks again when the delay expires.
    Recheck,
}

/// How matching rule weights contribute to a group's score.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupAggregation {
    /// Add the weights of all matching rules.
    Sum,
    /// Use only the largest matching weight, or zero if none match.
    Max,
}

/// Controls when a card has enough data to evaluate its qualification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadinessPolicy {
    /// Require usable inputs for every rule on the card.
    AllRules,
    /// Allow a decision when qualification can be resolved without unready rules.
    QualificationPaths,
}

/// Boolean condition used for overrides, requirements, and vetoes.
#[derive(Clone, Debug, PartialEq)]
pub enum ScoreExpression {
    /// Matches when the named rule matched, including its delay.
    Rule(String),
    /// Matches when the named group meets or exceeds the minimum score.
    Threshold {
        group: String,
        minimum: f64,
    },
    All(Vec<ScoreExpression>),
    Any(Vec<ScoreExpression>),
    AtLeast {
        minimum: usize,
        expressions: Vec<ScoreExpression>,
    },
    Not(Box<ScoreExpression>),
}

/// Tests a named indicator output over a window and awards points when it matches.
#[derive(Clone, Debug)]
pub struct IndicatorRule {
    pub indicator_id: String,
    pub output: String,
    pub threshold: f64,
    pub comparison: Comparison,
    /// Points awarded to each named group when the rule matches.
    pub group_weights: BTreeMap<String, f64>,
    /// Number of consecutive values, ending on the current bar, that must pass.
    pub lookback_period: usize,
    pub lookback_scope: LookbackScope,
    /// Optional inclusive minimum, in addition to the threshold comparison.
    pub lower_bound: Option<f64>,
    /// Optional inclusive maximum, in addition to the threshold comparison.
    pub upper_bound: Option<f64>,
    /// Number of subsequent evaluations before the first trigger can pass.
    pub initial_delay: usize,
    pub initial_delay_mode: DelayMode,
}

impl IndicatorRule {
    /// A positive output is a match unless a different comparison is specified.
    pub fn new(indicator_id: impl Into<String>, output: impl Into<String>) -> Self {
        Self {
            indicator_id: indicator_id.into(),
            output: output.into(),
            threshold: 0.0,
            comparison: Comparison::GreaterThan,
            group_weights: BTreeMap::new(),
            lookback_period: 1,
            lookback_scope: LookbackScope::Market,
            lower_bound: None,
            upper_bound: None,
            initial_delay: 0,
            initial_delay_mode: DelayMode::Continuous,
        }
    }

    pub fn compare(mut self, comparison: Comparison, threshold: f64) -> Self {
        self.comparison = comparison;
        self.threshold = threshold;
        self
    }

    pub fn greater_than(self, threshold: f64) -> Self {
        self.compare(Comparison::GreaterThan, threshold)
    }
    pub fn less_than(self, threshold: f64) -> Self {
        self.compare(Comparison::LessThan, threshold)
    }
    pub fn greater_than_or_equal(self, threshold: f64) -> Self {
        self.compare(Comparison::GreaterThanOrEqual, threshold)
    }
    pub fn less_than_or_equal(self, threshold: f64) -> Self {
        self.compare(Comparison::LessThanOrEqual, threshold)
    }

    pub fn group_weight(mut self, name: impl Into<String>, weight: f64) -> Self {
        self.group_weights.insert(name.into(), weight);
        self
    }

    /// Creates a rule with a one-bar market lookback, no bounds, and no delay.
    ///
    /// # Arguments
    /// - `indicator_id`: Identifier of the registered indicator.
    /// - `output`: Name of the indicator's series to test.
    /// - `threshold`: Finite value to compare each observation against.
    /// - `comparison`: Operator for the threshold test.
    /// - `group_weights`: Named groups and the finite points awarded on a match.
    ///
    /// # Returns
    /// A validated rule. Indicator references are checked later.
    ///
    /// # Errors
    /// Rejects blank identifiers or group names and non-finite numeric settings.
    pub fn from_parts(
        indicator_id: impl Into<String>,
        output: impl Into<String>,
        threshold: f64,
        comparison: Comparison,
        group_weights: BTreeMap<String, f64>,
    ) -> Result<Self> {
        let rule = Self {
            threshold,
            comparison,
            group_weights,
            ..Self::new(indicator_id, output)
        };
        rule.validate()?;
        Ok(rule)
    }

    fn validate(&self) -> Result<()> {
        if self.indicator_id.trim().is_empty()
            || self.output.trim().is_empty()
            || !self.threshold.is_finite()
            || self.lookback_period == 0
            || self.lower_bound.is_some_and(|value| !value.is_finite())
            || self.upper_bound.is_some_and(|value| !value.is_finite())
            || self
                .lower_bound
                .zip(self.upper_bound)
                .is_some_and(|(lower, upper)| lower > upper)
            || self
                .group_weights
                .iter()
                .any(|(group, weight)| group.trim().is_empty() || !weight.is_finite())
        {
            return Err(BacktestError::InvalidInput(
                "invalid confluence indicator rule",
            ));
        }
        Ok(())
    }

    /// Tests the `values` window ending at `index`, restricted to `position_start`
    /// for position rules. Returns `None` for insufficient or non-finite data,
    /// rather than treating an unavailable rule as a failed match.
    fn matches(&self, values: &[f64], index: usize, position_start: Option<usize>) -> Option<bool> {
        let start = match self.lookback_scope {
            LookbackScope::Market => index.saturating_add(1).saturating_sub(self.lookback_period),
            LookbackScope::Position => {
                let position_start = position_start?;
                index
                    .saturating_add(1)
                    .saturating_sub(self.lookback_period)
                    .max(position_start)
            }
        };
        if index + 1 - start < self.lookback_period {
            return None;
        }
        let window = &values[start..=index];
        if window.iter().any(|value| !value.is_finite()) {
            return None;
        }
        Some(window.iter().all(|value| {
            self.comparison.matches(*value, self.threshold)
                && self.lower_bound.is_none_or(|lower| *value >= lower)
                && self.upper_bound.is_none_or(|upper| *value <= upper)
        }))
    }
}

/// Configuration for one score card, which proposes one action when qualified.
///
/// The normal path requires all configured group thresholds. The override
/// provides an alternate path; requirements and vetoes apply to both paths.
#[derive(Clone, Debug)]
pub struct ConfluenceScoreConfig {
    pub id: String,
    pub side: SignalSide,
    /// Zero-based stage for a scale-in card, unset for other actions.
    pub scale_in_stage: Option<usize>,
    /// Rules keyed by the names used in score expressions and diagnostics.
    pub rules: BTreeMap<String, IndicatorRule>,
    /// Per-group aggregation; groups default to [`GroupAggregation::Sum`].
    pub group_aggregation: BTreeMap<String, GroupAggregation>,
    pub group_thresholds: BTreeMap<String, f64>,
    pub override_triggers: Option<ScoreExpression>,
    /// Named gates that must all match, even when the override matches.
    pub requirements: Vec<(String, ScoreExpression)>,
    /// Named gates that block qualification if any match.
    pub vetoes: Vec<(String, ScoreExpression)>,
    /// Number of subsequent evaluations before the qualified card can pass.
    pub initial_delay: usize,
    pub initial_delay_mode: DelayMode,
    pub readiness_policy: ReadinessPolicy,
}

impl ConfluenceScoreConfig {
    /// Start a long-entry card. Use `side` for another action.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            side: SignalSide::OpenLong,
            scale_in_stage: None,
            rules: BTreeMap::new(),
            group_aggregation: BTreeMap::new(),
            group_thresholds: BTreeMap::new(),
            override_triggers: None,
            requirements: Vec::new(),
            vetoes: Vec::new(),
            initial_delay: 0,
            initial_delay_mode: DelayMode::Continuous,
            readiness_policy: ReadinessPolicy::AllRules,
        }
    }

    pub fn side(mut self, side: SignalSide) -> Self {
        self.side = side;
        self
    }

    pub fn rule(mut self, name: impl Into<String>, rule: IndicatorRule) -> Self {
        self.rules.insert(name.into(), rule);
        self
    }

    pub fn group_threshold(mut self, group: impl Into<String>, threshold: f64) -> Self {
        self.group_thresholds.insert(group.into(), threshold);
        self
    }

    /// Creates a score card for an action other than `ScaleIn`.
    ///
    /// # Arguments
    /// - `id`: Card identifier used as the intent source.
    /// - `side`: Action the card proposes when it qualifies.
    /// - `rules`: Named rules used for scoring.
    /// - `group_thresholds`: Minimum scores for the normal path.
    ///
    /// # Returns
    /// A card that requires all rules to be ready, with sum aggregation and no delay.
    ///
    /// # Errors
    /// Rejects invalid rules, missing or unreachable group thresholds, a blank
    /// identifier, or `ScaleIn` without a stage. Use [`Self::scale_in`] for that action.
    pub fn from_parts(
        id: impl Into<String>,
        side: SignalSide,
        rules: BTreeMap<String, IndicatorRule>,
        group_thresholds: BTreeMap<String, f64>,
    ) -> Result<Self> {
        let card = Self {
            side,
            rules,
            group_thresholds,
            ..Self::new(id)
        };
        card.validate()?;
        Ok(card)
    }

    /// Creates a score card for adding to an existing long position.
    ///
    /// # Arguments
    /// - `id`: Card identifier used as the intent source.
    /// - `stage`: Zero-based addition number (the first addition is stage zero).
    /// - `rules`: Named rules used for scoring.
    /// - `group_thresholds`: Minimum scores for the normal path.
    ///
    /// # Returns
    /// A scale-in card with the same scoring defaults as [`Self::from_parts`].
    ///
    /// # Errors
    /// Rejects invalid rules, missing or unreachable group thresholds, or a
    /// blank identifier. Stage sequencing is checked when assembling a strategy.
    pub fn scale_in(
        id: impl Into<String>,
        stage: usize,
        rules: BTreeMap<String, IndicatorRule>,
        group_thresholds: BTreeMap<String, f64>,
    ) -> Result<Self> {
        let card = Self {
            side: SignalSide::ScaleIn,
            scale_in_stage: Some(stage),
            rules,
            group_thresholds,
            ..Self::new(id)
        };
        card.validate()?;
        Ok(card)
    }

    fn validate(&self) -> Result<()> {
        if self.id.trim().is_empty()
            || self.rules.is_empty()
            || self
                .rules
                .iter()
                .any(|(name, rule)| name.trim().is_empty() || rule.validate().is_err())
            || self
                .group_thresholds
                .iter()
                .any(|(group, value)| group.trim().is_empty() || !value.is_finite())
            || self
                .scale_in_stage
                .is_some_and(|_| self.side != SignalSide::ScaleIn)
            || (self.side == SignalSide::ScaleIn && self.scale_in_stage.is_none())
        {
            return Err(BacktestError::InvalidInput("invalid confluence score card"));
        }
        let groups: BTreeSet<_> = self
            .rules
            .values()
            .flat_map(|rule| rule.group_weights.keys().cloned())
            .collect();
        if groups.is_empty()
            || (self.group_thresholds.is_empty() && self.override_triggers.is_none())
            || self
                .group_thresholds
                .keys()
                .any(|group| !groups.contains(group))
            || self
                .group_aggregation
                .keys()
                .any(|group| !groups.contains(group))
        {
            return Err(BacktestError::InvalidInput(
                "score card thresholds and aggregation must reference weighted groups",
            ));
        }
        let maxima = groups
            .iter()
            .map(|group| {
                let weights = self
                    .rules
                    .values()
                    .filter_map(|rule| rule.group_weights.get(group))
                    .map(|weight| weight.max(0.0))
                    .collect::<Vec<_>>();
                let maximum = match self
                    .group_aggregation
                    .get(group)
                    .copied()
                    .unwrap_or(GroupAggregation::Sum)
                {
                    GroupAggregation::Sum => weights.iter().sum(),
                    GroupAggregation::Max => {
                        weights.into_iter().max_by(f64::total_cmp).unwrap_or(0.0)
                    }
                };
                (group.clone(), maximum)
            })
            .collect::<BTreeMap<_, _>>();
        if self
            .group_thresholds
            .iter()
            .any(|(group, threshold)| maxima.get(group).is_some_and(|maximum| threshold > maximum))
        {
            return Err(BacktestError::InvalidInput(
                "group threshold exceeds its maximum score",
            ));
        }
        for expression in self
            .override_triggers
            .iter()
            .chain(self.requirements.iter().map(|(_, expression)| expression))
            .chain(self.vetoes.iter().map(|(_, expression)| expression))
        {
            expression.validate(&self.rules, &groups)?;
            validate_override_thresholds(expression, &maxima)?;
        }
        if self
            .rules
            .values()
            .any(|rule| rule.lookback_scope == LookbackScope::Position)
            && !matches!(self.side, SignalSide::CloseLong | SignalSide::CloseShort)
        {
            return Err(BacktestError::InvalidInput(
                "position-scoped lookbacks require a close side",
            ));
        }
        Ok(())
    }
}

/// A single-symbol strategy built from indicator calculators and score cards.
///
/// Contextual evaluation uses prior fills to select eligible cards. It also
/// records decisions for diagnostics and keeps delay state across bars.
#[derive(Clone, Debug)]
pub struct ConfluenceScoringEngine {
    metadata: serde_json::Map<String, serde_json::Value>,
    fixed_amount: Option<f64>,
    name: String,
    symbol: String,
    sources: Vec<DataSource>,
    precomputed: IndicatorValues,
    indicators: Vec<IndicatorConfig>,
    cards: Vec<ConfluenceScoreConfig>,
    position_fraction: f64,
    long_rules: LongRules,
    short_rules: Option<LongRules>,
    scaling_rules: Option<ScalingRules>,
    decision_log: RefCell<Vec<DecisionTrace>>,
    delay_states: RefCell<BTreeMap<String, DelayState>>,
}

impl ConfluenceScoringEngine {
    /// Assembles a scoring strategy from reusable calculators and score cards.
    ///
    /// # Arguments
    /// - `name`: Label reported in backtest results.
    /// - `symbol`: Study symbol this strategy can trade.
    /// - `indicators`: Calculators referenced by the cards' rules.
    /// - `cards`: Score cards, each with a unique action or scale-in stage.
    ///
    /// # Returns
    /// A strategy with a `1.0` base sizing fraction and no optional risk or
    /// scaling rules. If `cards` contains scale-in actions, set scaling rules
    /// before running the strategy.
    ///
    /// # Errors
    /// Rejects empty names or configurations, duplicate IDs or actions,
    /// unknown indicator IDs, and noncontiguous scale-in stages.
    pub fn new(
        name: impl Into<String>,
        symbol: impl Into<String>,
        indicators: Vec<IndicatorConfig>,
        cards: Vec<ConfluenceScoreConfig>,
    ) -> Result<Self> {
        let strategy = Self {
            metadata: Default::default(),
            fixed_amount: None,
            name: name.into(),
            symbol: symbol.into(),
            sources: Vec::new(),
            precomputed: BTreeMap::new(),
            indicators,
            cards,
            position_fraction: 1.0,
            long_rules: LongRules::default(),
            short_rules: None,
            scaling_rules: None,
            decision_log: RefCell::new(Vec::new()),
            delay_states: RefCell::new(BTreeMap::new()),
        };
        strategy.validate()?;
        Ok(strategy)
    }

    /// Returns the strategy with its base sizing `fraction` replaced.
    ///
    /// # Errors
    /// Rejects a non-finite `fraction` or one outside `(0, 1]`.
    pub fn with_position_fraction(mut self, fraction: f64) -> Result<Self> {
        if !fraction.is_finite() || fraction <= 0.0 || fraction > 1.0 {
            return Err(BacktestError::InvalidInput(
                "position fraction must be greater than zero and at most one",
            ));
        }
        self.position_fraction = fraction;
        Ok(self)
    }

    /// Returns the strategy with the supplied risk and sizing `rules`.
    /// The vector engine validates these rules before execution.
    pub fn with_long_rules(mut self, rules: LongRules) -> Self {
        self.long_rules = rules;
        self
    }

    /// Returns the strategy with staged sizing and cooldowns from `rules`.
    ///
    /// # Errors
    /// Rejects invalid sizing fractions or entry counts. If scale-in cards
    /// are present, `max_entries` must equal the number of stages plus the opening fill.
    pub fn with_scaling_rules(mut self, rules: ScalingRules) -> Result<Self> {
        if rules.max_entries == 0
            || !rules.initial_entry_fraction.is_finite()
            || rules.initial_entry_fraction <= 0.0
            || rules.initial_entry_fraction > 1.0
            || rules
                .scale_in_fractions
                .iter()
                .chain(&rules.scale_out_fractions)
                .any(|fraction| !fraction.is_finite() || *fraction <= 0.0 || *fraction > 1.0)
            || rules
                .max_position_fraction
                .is_some_and(|fraction| !fraction.is_finite() || fraction <= 0.0 || fraction > 1.0)
        {
            return Err(BacktestError::InvalidInput("invalid scaling rules"));
        }
        self.scaling_rules = Some(rules);
        self.validate()?;
        Ok(self)
    }

    /// Evaluates each score card across chronological `bars` without simulating fills.
    ///
    /// # Returns
    /// One bar-aligned qualification mask per card, in configuration order.
    /// Position-scoped rules cannot match because no position is simulated.
    ///
    /// # Errors
    /// Propagates calculator errors and reports missing or malformed outputs.
    pub fn generate_signal_series(&self, bars: &[Bar]) -> Result<Vec<SignalSeries>> {
        let values = self.evaluate_indicators(bars)?;
        let mut delay_states = BTreeMap::new();
        let mut series = Vec::with_capacity(self.cards.len());
        for card in &self.cards {
            let mut mask = Vec::with_capacity(bars.len());
            for index in 0..bars.len() {
                let evaluated =
                    self.evaluate_card(card, &values, index, None, &mut delay_states)?;
                mask.push(evaluated.ready && evaluated.passed);
            }
            series.push(SignalSeries {
                symbol: self.symbol.clone(),
                side: card.side,
                source: card.id.clone(),
                values: mask,
                scale_in_stage: card.scale_in_stage,
            });
        }
        Ok(series)
    }

    fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty()
            || self.symbol.trim().is_empty()
            || self.indicators.is_empty()
            || self.cards.is_empty()
        {
            return Err(BacktestError::InvalidInput(
                "confluence strategy requires a name, symbol, indicators, and cards",
            ));
        }
        let indicator_ids: BTreeSet<_> = self
            .indicators
            .iter()
            .map(|config| config.id.as_str())
            .collect();
        if indicator_ids.len() != self.indicators.len() {
            return Err(BacktestError::InvalidInput("duplicate indicator id"));
        }
        for config in &self.indicators {
            if config.id.trim().is_empty()
                || config.minimum_history == 0
                || config.calculate.is_none()
                || config.columns.iter().any(|c| c.trim().is_empty())
                || config.columns.iter().collect::<BTreeSet<_>>().len() != config.columns.len()
            {
                return Err(BacktestError::InvalidInput(
                    "invalid indicator configuration",
                ));
            }
        }
        let mut card_ids = BTreeSet::new();
        let mut actions = BTreeSet::new();
        for card in &self.cards {
            card.validate()?;
            if !card_ids.insert(card.id.as_str()) {
                return Err(BacktestError::InvalidInput("duplicate confluence card id"));
            }
            let action = (card.side, card.scale_in_stage);
            if !actions.insert(action) {
                return Err(BacktestError::InvalidInput(
                    "duplicate confluence card action",
                ));
            }
            for rule in card.rules.values() {
                if !indicator_ids.contains(rule.indicator_id.as_str()) {
                    return Err(BacktestError::InvalidInput(
                        "confluence rule references an unknown indicator",
                    ));
                }
                if self.indicators.iter().any(|i| {
                    i.id == rule.indicator_id
                        && !i.columns.is_empty()
                        && !i.columns.contains(&rule.output)
                }) {
                    return Err(BacktestError::InvalidInput(
                        "rule references an undeclared indicator output",
                    ));
                }
            }
        }
        let mut stages: Vec<_> = self
            .cards
            .iter()
            .filter_map(|card| (card.side == SignalSide::ScaleIn).then_some(card.scale_in_stage?))
            .collect();
        stages.sort_unstable();
        if stages.iter().copied().ne(0..stages.len()) {
            return Err(BacktestError::InvalidInput(
                "scale-in stages must be contiguous from zero",
            ));
        }
        if !stages.is_empty()
            && self
                .scaling_rules
                .as_ref()
                .is_some_and(|rules| rules.max_entries != stages.len() + 1)
        {
            return Err(BacktestError::InvalidInput(
                "scale-in cards require matching scaling max_entries",
            ));
        }
        Ok(())
    }

    fn evaluate_indicators(&self, bars: &[Bar]) -> Result<IndicatorValues> {
        self.indicators
            .iter()
            .map(|config| {
                let outputs = match self.precomputed.get(&config.id) {
                    Some(outputs) => outputs.clone(),
                    None => Arc::new(config.evaluate(bars)?),
                };
                Ok((config.id.clone(), outputs))
            })
            .collect()
    }

    /// Evaluates `card` at `index` using the precomputed indicator `values`.
    /// `position_start` anchors position lookbacks; `delay_states` tracks
    /// rule and card triggers across evaluations. Returns the qualification
    /// flags and scoring breakdown, or an error for missing outputs or a rewind.
    fn evaluate_card(
        &self,
        card: &ConfluenceScoreConfig,
        values: &IndicatorValues,
        index: usize,
        position_start: Option<usize>,
        delay_states: &mut BTreeMap<String, DelayState>,
    ) -> Result<CardEvaluation> {
        let mut matches = BTreeMap::new();
        let mut rule_readiness = BTreeMap::new();
        let mut raw_score_by_group = BTreeMap::<String, Vec<(String, bool, f64)>>::new();
        let mut indicators = Vec::new();

        for (name, rule) in &card.rules {
            let outputs = values
                .get(&rule.indicator_id)
                .ok_or(BacktestError::InvalidInput("missing configured indicator"))?;
            let series = outputs
                .get(&rule.output)
                .ok_or(BacktestError::InvalidInput(
                    "indicator output is not configured",
                ))?;
            let config = self
                .indicators
                .iter()
                .find(|config| config.id == rule.indicator_id)
                .ok_or(BacktestError::InvalidInput("missing configured indicator"))?;
            // Secondary series already mask their own warm-up before alignment.
            let secondary = self
                .sources
                .first()
                .zip(config.source.as_ref())
                .is_some_and(|(primary, id)| primary.identifier != *id);
            let output_ready = secondary || index + 1 >= config.minimum_history;
            let raw_match = output_ready
                .then(|| rule.matches(series, index, position_start))
                .flatten();
            let value = series.get(index).copied().filter(|value| value.is_finite());
            indicators.push(IndicatorValue {
                indicator: rule.indicator_id.clone(),
                output: rule.output.clone(),
                value,
            });
            let Some(raw_match) = raw_match else {
                rule_readiness.insert(name.clone(), false);
                matches.insert(name.clone(), false);
                continue;
            };
            rule_readiness.insert(name.clone(), true);
            let matched = if rule.initial_delay == 0 {
                raw_match
            } else {
                delay_result(
                    delay_states,
                    format!("{}:rule:{name}", card.id),
                    index,
                    raw_match,
                    rule.initial_delay,
                    rule.initial_delay_mode,
                    position_start,
                )?
            };
            matches.insert(name.clone(), matched);
            for (group, weight) in &rule.group_weights {
                raw_score_by_group.entry(group.clone()).or_default().push((
                    name.clone(),
                    matched,
                    *weight,
                ));
            }
        }

        let mut group_scores = BTreeMap::new();
        let mut group_results = Vec::new();
        let mut rule_results = Vec::new();
        // Credit only the winning rule in max-aggregated trace rows.
        let mut max_winners = BTreeMap::<String, String>::new();
        for (group, contributions) in raw_score_by_group {
            let score = match card
                .group_aggregation
                .get(&group)
                .copied()
                .unwrap_or(GroupAggregation::Sum)
            {
                GroupAggregation::Sum => contributions
                    .iter()
                    .filter(|(_, matched, _)| *matched)
                    .map(|(_, _, weight)| *weight)
                    .sum(),
                GroupAggregation::Max => {
                    let mut winner: Option<(&str, f64)> = None;
                    for (name, matched, weight) in &contributions {
                        if *matched
                            && winner.is_none_or(|(_, current)| weight.total_cmp(&current).is_gt())
                        {
                            winner = Some((name, *weight));
                        }
                    }
                    if let Some((name, weight)) = winner {
                        max_winners.insert(group.clone(), name.to_owned());
                        weight
                    } else {
                        0.0
                    }
                }
            };
            let matched_rules = contributions
                .iter()
                .filter(|(_, matched, _)| *matched)
                .count();
            for (name, matched, weight) in contributions {
                let points = if matched {
                    match card
                        .group_aggregation
                        .get(&group)
                        .copied()
                        .unwrap_or(GroupAggregation::Sum)
                    {
                        GroupAggregation::Sum => weight,
                        GroupAggregation::Max
                            if max_winners
                                .get(&group)
                                .is_some_and(|winner| winner == &name) =>
                        {
                            weight
                        }
                        GroupAggregation::Max => 0.0,
                    }
                } else {
                    0.0
                };
                rule_results.push(RuleDecision {
                    name,
                    group: group.clone(),
                    matched,
                    points,
                });
            }
            group_scores.insert(group.clone(), score);
            let threshold = card.group_thresholds.get(&group).copied();
            group_results.push(GroupScore {
                name: group,
                matches: matched_rules,
                score,
                threshold,
                passed: threshold.is_none_or(|threshold| score >= threshold),
            });
        }

        let normal_passed = !card.group_thresholds.is_empty()
            && card.group_thresholds.iter().all(|(group, threshold)| {
                group_scores
                    .get(group)
                    .is_some_and(|score| score >= threshold)
            });
        let override_passed = card
            .override_triggers
            .as_ref()
            .is_some_and(|expression| expression.evaluate(&matches, &group_scores));
        let requirement_results = card
            .requirements
            .iter()
            .map(|(name, expression)| GateDecision {
                name: name.clone(),
                category: "requirement".to_owned(),
                matched: expression.evaluate(&matches, &group_scores),
            })
            .collect::<Vec<_>>();
        let veto_results = card
            .vetoes
            .iter()
            .map(|(name, expression)| GateDecision {
                name: name.clone(),
                category: "veto".to_owned(),
                matched: expression.evaluate(&matches, &group_scores),
            })
            .collect::<Vec<_>>();
        let requirements_passed = requirement_results.iter().all(|gate| gate.matched);
        let veto_triggered = veto_results.iter().any(|gate| gate.matched);
        let qualification_state =
            qualification_state(card, &matches, &group_scores, &rule_readiness);
        let ready = match card.readiness_policy {
            ReadinessPolicy::AllRules => rule_readiness.values().all(|ready| *ready),
            ReadinessPolicy::QualificationPaths => qualification_state != EvalState::Unknown,
        };
        let raw_passed =
            ready && requirements_passed && !veto_triggered && (normal_passed || override_passed);
        let passed = if card.initial_delay == 0 {
            raw_passed
        } else {
            delay_result(
                delay_states,
                format!("{}:card", card.id),
                index,
                ready && raw_passed,
                card.initial_delay,
                card.initial_delay_mode,
                position_start,
            )?
        };
        Ok(CardEvaluation {
            ready,
            passed,
            normal_passed,
            override_passed,
            requirements_passed,
            veto_triggered,
            score: group_scores.values().sum(),
            groups: group_results,
            rules: rule_results,
            gates: requirement_results
                .into_iter()
                .chain(veto_results)
                .collect(),
            indicators,
        })
    }
}

impl Strategy for ConfluenceScoringEngine {
    fn short_rules(&self) -> LongRules {
        self.short_rules.unwrap_or(self.long_rules)
    }
    fn strategy_metadata(&self) -> serde_json::Map<String, serde_json::Value> {
        self.metadata.clone()
    }
    fn fixed_amount(&self) -> Option<f64> {
        self.fixed_amount
    }

    fn checkpoint_key(&self) -> String {
        format!("{}:{:?}:{:?}", self.name(), self.indicators, self.cards)
    }

    fn data_sources(&self) -> Vec<DataSource> {
        self.sources.clone()
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn validate_strategy(&self) -> Result<()> {
        self.validate()?;
        if self
            .cards
            .iter()
            .any(|card| card.side == SignalSide::ScaleIn)
            && self.scaling_rules.is_none()
        {
            return Err(BacktestError::InvalidInput(
                "scale-in cards require scaling rules",
            ));
        }
        Ok(())
    }

    fn position_fraction(&self) -> f64 {
        self.position_fraction
    }

    fn long_rules(&self) -> LongRules {
        self.long_rules
    }

    fn scaling_rules(&self) -> Option<ScalingRules> {
        self.scaling_rules.clone()
    }

    fn symbol(&self) -> Option<&str> {
        Some(&self.symbol)
    }

    fn uses_contextual_signals(&self) -> bool {
        true
    }

    fn decision_traces(&self) -> Vec<DecisionTrace> {
        self.decision_log.borrow().clone()
    }

    fn start_run(&self) {
        self.decision_log.borrow_mut().clear();
        self.delay_states.borrow_mut().clear();
    }

    /// In batch mode, only long open/close cards are considered; the first
    /// qualifying card in configuration order wins for each bar.
    fn generate_signals(&self, bars: &[Bar]) -> Result<Vec<Signal>> {
        let values = self.evaluate_indicators(bars)?;
        let mut delay_states = BTreeMap::new();
        let mut signals = vec![Signal::Hold; bars.len()];
        for (index, signal) in signals.iter_mut().enumerate() {
            for card in &self.cards {
                if !matches!(card.side, SignalSide::OpenLong | SignalSide::CloseLong) {
                    continue;
                }
                let evaluated =
                    self.evaluate_card(card, &values, index, None, &mut delay_states)?;
                if evaluated.ready && evaluated.passed {
                    *signal = match card.side {
                        SignalSide::OpenLong => Signal::OpenLong,
                        SignalSide::CloseLong => Signal::CloseLong,
                        _ => unreachable!(),
                    };
                    break;
                }
            }
        }
        Ok(signals)
    }

    fn generate_intents(
        &self,
        bars: &[Bar],
        context: &StrategyContext,
    ) -> Result<Vec<SignalIntent>> {
        let calculated;
        let values = if self.precomputed.len() == self.indicators.len() {
            &self.precomputed
        } else {
            calculated = self.evaluate_indicators(bars)?;
            &calculated
        };
        let mut intents = Vec::new();
        let mut delay_states = self.delay_states.borrow_mut();
        let mut decision_log = self.decision_log.borrow_mut();
        for card in &self.cards {
            let position_start = match card.side {
                SignalSide::CloseLong | SignalSide::ScaleIn | SignalSide::ScaleOut => {
                    context.long_opened_at
                }
                SignalSide::CloseShort => context.short_opened_at,
                SignalSide::OpenLong | SignalSide::OpenShort => None,
            };
            let skipped_reason = match card.side {
                SignalSide::CloseLong | SignalSide::ScaleOut if context.long_units <= 0.0 => {
                    Some("confluence.long_exit_requires_position")
                }
                SignalSide::CloseShort if context.short_units <= 0.0 => {
                    Some("confluence.short_exit_requires_position")
                }
                SignalSide::ScaleIn if context.long_units <= 0.0 => {
                    Some("confluence.scale_in_requires_position")
                }
                SignalSide::OpenLong
                    if !context.evaluate_entry_signals
                        && (context.long_units > 0.0 || context.short_units > 0.0) =>
                {
                    Some("confluence.open_long_position_exists")
                }
                SignalSide::OpenShort
                    if !context.evaluate_entry_signals
                        && (context.short_units > 0.0 || context.long_units > 0.0) =>
                {
                    Some("confluence.open_short_position_exists")
                }
                SignalSide::ScaleIn
                    if card.scale_in_stage != Some(context.long_entry_count.saturating_sub(1)) =>
                {
                    Some(
                        if card.scale_in_stage.unwrap_or(0)
                            < context.long_entry_count.saturating_sub(1)
                        {
                            "confluence.scale_in_stage_completed"
                        } else {
                            "confluence.scale_in_stage_inactive"
                        },
                    )
                }
                _ => None,
            };
            if let Some(reason) = skipped_reason {
                decision_log.push(DecisionTrace {
                    card_name: card.id.clone(),
                    ready: false,
                    passed: false,
                    normal_path: false,
                    override_path: false,
                    requirements_passed: false,
                    veto_triggered: false,
                    score: 0.0,
                    groups: Vec::new(),
                    rules: Vec::new(),
                    gates: Vec::new(),
                    indicators: Vec::new(),
                    signal_reason: Some(reason.to_owned()),
                });
                continue;
            }
            let index = bars.len().saturating_sub(1);
            let evaluated =
                self.evaluate_card(card, values, index, position_start, &mut delay_states)?;
            let trace = DecisionTrace {
                card_name: card.id.clone(),
                ready: evaluated.ready,
                passed: evaluated.passed,
                normal_path: evaluated.normal_passed,
                override_path: evaluated.override_passed,
                requirements_passed: evaluated.requirements_passed,
                veto_triggered: evaluated.veto_triggered,
                score: evaluated.score,
                groups: evaluated.groups.clone(),
                rules: evaluated.rules.clone(),
                gates: evaluated.gates.clone(),
                indicators: evaluated.indicators.clone(),
                signal_reason: None,
            };
            decision_log.push(trace.clone());
            if !evaluated.ready || !evaluated.passed {
                continue;
            }
            intents.push(SignalIntent {
                symbol: self.symbol.clone(),
                side: card.side,
                source: card.id.clone(),
                scale_in_stage: card.scale_in_stage,
                scale_out_fraction: (card.side == SignalSide::ScaleOut).then(|| {
                    self.scaling_rules
                        .as_ref()
                        .map(|rules| rules.scale_out_fraction(context.scale_out_count))
                        .unwrap_or(0.5)
                }),
                decision_trace: Some(trace),
            });
        }
        Ok(intents)
    }
}

#[derive(Debug)]
struct CardEvaluation {
    ready: bool,
    passed: bool,
    normal_passed: bool,
    override_passed: bool,
    requirements_passed: bool,
    veto_triggered: bool,
    score: f64,
    groups: Vec<GroupScore>,
    rules: Vec<RuleDecision>,
    gates: Vec<GateDecision>,
    indicators: Vec<IndicatorValue>,
}

#[derive(Clone, Debug, Default)]
struct DelayState {
    anchor: Option<usize>,
    previous_index: Option<usize>,
    elapsed: Option<usize>,
    passed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EvalState {
    True,
    False,
    Unknown,
}

fn validate_override_thresholds(
    expression: &ScoreExpression,
    maxima: &BTreeMap<String, f64>,
) -> Result<()> {
    match expression {
        ScoreExpression::Threshold { group, minimum }
            if maxima.get(group).is_some_and(|maximum| minimum > maximum) =>
        {
            Err(BacktestError::InvalidInput(
                "override threshold exceeds its maximum score",
            ))
        }
        ScoreExpression::All(expressions)
        | ScoreExpression::Any(expressions)
        | ScoreExpression::AtLeast { expressions, .. } => {
            for expression in expressions {
                validate_override_thresholds(expression, maxima)?;
            }
            Ok(())
        }
        ScoreExpression::Not(expression) => validate_override_thresholds(expression, maxima),
        _ => Ok(()),
    }
}

impl EvalState {
    fn all(states: impl IntoIterator<Item = Self>) -> Self {
        let mut unknown = false;
        for state in states {
            match state {
                Self::False => return Self::False,
                Self::Unknown => unknown = true,
                Self::True => {}
            }
        }
        if unknown { Self::Unknown } else { Self::True }
    }

    fn any(states: impl IntoIterator<Item = Self>) -> Self {
        let mut unknown = false;
        for state in states {
            match state {
                Self::True => return Self::True,
                Self::Unknown => unknown = true,
                Self::False => {}
            }
        }
        if unknown { Self::Unknown } else { Self::False }
    }

    fn not(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }
}

/// Resolves qualification without assuming unavailable rules failed.
/// `matches` and `scores` hold current results; `readiness` indicates which
/// rules can be evaluated. Returns `Unknown` if missing data prevents a decision.
fn qualification_state(
    card: &ConfluenceScoreConfig,
    matches: &BTreeMap<String, bool>,
    scores: &BTreeMap<String, f64>,
    readiness: &BTreeMap<String, bool>,
) -> EvalState {
    let group_state = |group: &str, threshold: f64| {
        if card.rules.iter().any(|(name, rule)| {
            rule.group_weights.contains_key(group) && !readiness.get(name).copied().unwrap_or(false)
        }) {
            EvalState::Unknown
        } else if scores.get(group).is_some_and(|score| *score >= threshold) {
            EvalState::True
        } else {
            EvalState::False
        }
    };
    let expression_state =
        |expression: &ScoreExpression| expression.state(matches, readiness, &group_state);
    let normal = if card.group_thresholds.is_empty() {
        EvalState::False
    } else {
        EvalState::all(
            card.group_thresholds
                .iter()
                .map(|(group, threshold)| group_state(group, *threshold)),
        )
    };
    let override_state = card
        .override_triggers
        .as_ref()
        .map(expression_state)
        .unwrap_or(EvalState::False);
    let requirements = card
        .requirements
        .iter()
        .map(|(_, expression)| expression_state(expression));
    let vetoes = card
        .vetoes
        .iter()
        .map(|(_, expression)| expression_state(expression).not());
    EvalState::all(
        requirements
            .chain(vetoes)
            .chain([EvalState::any([normal, override_state])]),
    )
}

/// Advances the trigger stored under `key` in `states` for bar `index`.
/// A change to the position `anchor` clears the timer. Returns whether the
/// condition is `triggered` after the required `delay` for the given `mode`.
/// Repeated evaluations of the same bar reuse the result; rewinding is an error.
fn delay_result(
    states: &mut BTreeMap<String, DelayState>,
    key: String,
    index: usize,
    triggered: bool,
    delay: usize,
    mode: DelayMode,
    anchor: Option<usize>,
) -> Result<bool> {
    let state = states.entry(key).or_default();
    if state.anchor != anchor {
        *state = DelayState {
            anchor,
            ..DelayState::default()
        };
    }
    if state.previous_index == Some(index) {
        return Ok(state.passed);
    }
    if state
        .previous_index
        .is_some_and(|previous| index < previous)
    {
        return Err(BacktestError::InvalidInput(
            "delayed confluence evaluation cannot rewind",
        ));
    }
    // The trigger bar starts at zero; only later evaluations advance the delay.
    let elapsed = match (state.elapsed, triggered, mode) {
        (None, true, _) => Some(0),
        (None, false, _) => None,
        (Some(_), false, DelayMode::Continuous) => None,
        (Some(elapsed), triggered, _) => {
            let elapsed = elapsed.saturating_add(1).min(delay);
            if elapsed == delay && !triggered {
                None
            } else {
                Some(elapsed)
            }
        }
    };
    state.elapsed = elapsed;
    state.previous_index = Some(index);
    state.passed = triggered && elapsed == Some(delay);
    Ok(state.passed)
}

impl ScoreExpression {
    fn evaluate(&self, matches: &BTreeMap<String, bool>, scores: &BTreeMap<String, f64>) -> bool {
        match self {
            Self::Rule(name) => matches.get(name).copied().unwrap_or(false),
            Self::Threshold { group, minimum } => {
                scores.get(group).is_some_and(|score| score >= minimum)
            }
            Self::All(expressions) => expressions
                .iter()
                .all(|expression| expression.evaluate(matches, scores)),
            Self::Any(expressions) => expressions
                .iter()
                .any(|expression| expression.evaluate(matches, scores)),
            Self::AtLeast {
                minimum,
                expressions,
            } => {
                expressions
                    .iter()
                    .filter(|expression| expression.evaluate(matches, scores))
                    .count()
                    >= *minimum
            }
            Self::Not(expression) => !expression.evaluate(matches, scores),
        }
    }

    fn validate(
        &self,
        rules: &BTreeMap<String, IndicatorRule>,
        groups: &BTreeSet<String>,
    ) -> Result<()> {
        match self {
            Self::Rule(name) if !rules.contains_key(name) => Err(BacktestError::InvalidInput(
                "expression references an unknown rule",
            )),
            Self::Threshold { group, minimum }
                if !groups.contains(group) || !minimum.is_finite() =>
            {
                Err(BacktestError::InvalidInput(
                    "expression references an invalid scoring group",
                ))
            }
            Self::All(expressions) | Self::Any(expressions) if expressions.is_empty() => Err(
                BacktestError::InvalidInput("compound expressions require at least one child"),
            ),
            Self::All(expressions) | Self::Any(expressions) => {
                for expression in expressions {
                    expression.validate(rules, groups)?;
                }
                Ok(())
            }
            Self::AtLeast {
                minimum,
                expressions,
            } if *minimum == 0 || *minimum > expressions.len() => {
                Err(BacktestError::InvalidInput("invalid at-least expression"))
            }
            Self::AtLeast { expressions, .. } => {
                for expression in expressions {
                    expression.validate(rules, groups)?;
                }
                Ok(())
            }
            Self::Not(expression) => expression.validate(rules, groups),
            _ => Ok(()),
        }
    }

    fn state(
        &self,
        matches: &BTreeMap<String, bool>,
        readiness: &BTreeMap<String, bool>,
        group_state: &impl Fn(&str, f64) -> EvalState,
    ) -> EvalState {
        match self {
            Self::Rule(name) => match readiness.get(name).copied() {
                Some(false) | None => EvalState::Unknown,
                Some(true) => {
                    if matches.get(name).copied().unwrap_or(false) {
                        EvalState::True
                    } else {
                        EvalState::False
                    }
                }
            },
            Self::Threshold { group, minimum } => group_state(group, *minimum),
            Self::All(expressions) => EvalState::all(
                expressions
                    .iter()
                    .map(|expression| expression.state(matches, readiness, group_state)),
            ),
            Self::Any(expressions) => EvalState::any(
                expressions
                    .iter()
                    .map(|expression| expression.state(matches, readiness, group_state)),
            ),
            Self::AtLeast {
                minimum,
                expressions,
            } => {
                let states = expressions
                    .iter()
                    .map(|expression| expression.state(matches, readiness, group_state))
                    .collect::<Vec<_>>();
                let passed = states
                    .iter()
                    .filter(|state| **state == EvalState::True)
                    .count();
                let unresolved = states
                    .iter()
                    .filter(|state| **state == EvalState::Unknown)
                    .count();
                if passed >= *minimum {
                    EvalState::True
                } else if passed + unresolved < *minimum {
                    EvalState::False
                } else {
                    EvalState::Unknown
                }
            }
            Self::Not(expression) => expression.state(matches, readiness, group_state).not(),
        }
    }
}
