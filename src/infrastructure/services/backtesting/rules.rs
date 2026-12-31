use crate::domain::models::Bar;
use crate::domain::{BacktestError, Result};
use crate::strategies::{
    LongRules, ScalingRules, Signal, SignalIntent, SignalSide, StopLoss, Strategy, StrategyContext,
};

pub(super) fn batch_signals(strategy: &dyn Strategy, bars: &[Bar]) -> Result<Vec<Signal>> {
    let signals = strategy.generate_signals(bars)?;
    if signals.len() != bars.len() {
        return Err(BacktestError::SignalCount {
            expected: bars.len(),
            actual: signals.len(),
        });
    }
    Ok(signals)
}

pub(super) fn validate_rules(rules: LongRules, scaling: Option<&ScalingRules>) -> Result<()> {
    let valid_fraction = |value: f64| value.is_finite() && value > 0.0 && value <= 1.0;
    if rules
        .take_profit
        .is_some_and(|profit| !profit.is_finite() || profit <= 0.0)
        || rules.max_exposure.is_some_and(|cap| !valid_fraction(cap))
        || rules.stop_loss.is_some_and(|stop| match stop {
            StopLoss::Fixed(loss) | StopLoss::Trailing(loss) => {
                !valid_fraction(loss) || loss == 1.0
            }
        })
    {
        return Err(BacktestError::InvalidInput("invalid long risk rules"));
    }
    if scaling.is_some_and(|rules| {
        rules.max_entries == 0
            || !valid_fraction(rules.initial_entry_fraction)
            || rules
                .scale_in_fractions
                .iter()
                .chain(&rules.scale_out_fractions)
                .any(|fraction| !valid_fraction(*fraction))
            || rules
                .max_position_fraction
                .is_some_and(|cap| !valid_fraction(cap))
    }) {
        return Err(BacktestError::InvalidInput("invalid scaling rules"));
    }
    Ok(())
}

pub(super) fn legacy_intent(
    signal: Signal,
    source: &str,
    context: &StrategyContext,
) -> Option<SignalIntent> {
    let side = match signal {
        Signal::Hold => return None,
        Signal::OpenLong => SignalSide::OpenLong,
        Signal::CloseLong => SignalSide::CloseLong,
        Signal::ScaleIn => SignalSide::ScaleIn,
        Signal::ScaleOut => SignalSide::ScaleOut,
        Signal::OpenShort => SignalSide::OpenShort,
        Signal::CloseShort => SignalSide::CloseShort,
    };
    Some(SignalIntent {
        symbol: context.symbol.clone(),
        side,
        source: source.to_owned(),
        scale_in_stage: None,
        scale_out_fraction: None,
        decision_trace: None,
    })
}

pub(super) fn risk_exit(strategy: &str, symbol: &str, side: SignalSide) -> SignalIntent {
    SignalIntent {
        symbol: symbol.to_owned(),
        side,
        source: format!("{strategy}:risk"),
        scale_in_stage: None,
        scale_out_fraction: None,
        decision_trace: None,
    }
}

/// Checks a proposed `budget` against the cash-based per-order cap in `rules`
/// and the equity-based total cap in `scaling`, including `current_exposure`.
pub(super) fn exposure_allows(
    budget: f64,
    current_exposure: f64,
    equity: f64,
    cash: f64,
    rules: LongRules,
    scaling: Option<&ScalingRules>,
) -> bool {
    if budget <= 0.0
        || rules.max_exposure.is_some_and(|cap| budget > cash * cap)
        || scaling
            .and_then(|scaling| scaling.max_position_fraction)
            .is_some_and(|cap| current_exposure + budget > equity * cap)
    {
        return false;
    }
    true
}

pub(super) fn ensure_quantity(quantity: f64) -> Result<()> {
    if !quantity.is_finite() || quantity <= 0.0 {
        return Err(BacktestError::InvalidAccountValue);
    }
    Ok(())
}

pub(super) fn to_legacy_signal(side: SignalSide) -> Signal {
    match side {
        SignalSide::OpenLong => Signal::OpenLong,
        SignalSide::CloseLong => Signal::CloseLong,
        SignalSide::ScaleIn => Signal::ScaleIn,
        SignalSide::ScaleOut => Signal::ScaleOut,
        SignalSide::OpenShort => Signal::OpenShort,
        SignalSide::CloseShort => Signal::CloseShort,
    }
}
