use quantrig_rs::app::Bar;

/// Computes an exponential moving average seeded with the first input value.
///
/// # Arguments
/// - `values`: Observations in chronological order.
/// - `period`: Smoothing period in observations.
///
/// # Returns
/// One EMA value per observation, with no warm-up gap. Empty input returns an
/// empty vector.
fn ema(values: &[f64], period: usize) -> Vec<f64> {
    let alpha = 2.0 / (period as f64 + 1.0);
    let mut previous = values.first().copied().unwrap_or_default();
    values
        .iter()
        .map(|&value| {
            if previous != value {
                previous = (1.0 - alpha) * previous + alpha * value;
            }
            previous
        })
        .collect()
}

/// Computes the fast EMA minus the slow EMA.
///
/// # Arguments
/// - `values`: Observations in chronological order.
/// - `fast`: Smoothing period for the fast EMA.
/// - `slow`: Smoothing period for the slow EMA.
///
/// # Returns
/// One spread per observation. For finite inputs, a positive spread means the
/// fast EMA is above the slow EMA.
pub fn ema_spread(values: &[f64], fast: usize, slow: usize) -> Vec<f64> {
    ema(values, fast)
        .into_iter()
        .zip(ema(values, slow))
        .map(|(fast, slow)| fast - slow)
        .collect()
}

/// Computes the MACD histogram using 12- and 26-observation EMAs and a
/// 9-observation signal EMA.
///
/// # Arguments
/// - `values`: Observations in chronological order.
///
/// # Returns
/// One histogram value per observation: the MACD line minus its signal line.
pub fn macd_histogram(values: &[f64]) -> Vec<f64> {
    let line = ema_spread(values, 12, 26);
    line.iter().zip(ema(&line, 9)).map(|(a, b)| a - b).collect()
}

/// Computes RSI from rolling sums of gains and losses, without Wilder smoothing.
///
/// # Arguments
/// - `values`: Observations in chronological order.
/// - `period`: Number of consecutive changes per window; each window needs
///   `period + 1` observations.
///
/// # Returns
/// One RSI value per observation. The first `period` positions (or the entire
/// output if shorter) are `NaN`. A flat window also yields `NaN`; a window with
/// gains but no losses yields `100.0`.
pub fn rsi(values: &[f64], period: usize) -> Vec<f64> {
    let mut result = vec![f64::NAN; values.len()];
    for (out, window) in result
        .iter_mut()
        .skip(period)
        .zip(values.windows(period + 1))
    {
        let (gain, loss) = window.windows(2).fold((0.0, 0.0), |(gain, loss), w| {
            let change = w[1] - w[0];
            (gain + change.max(0.0), loss + (-change).max(0.0))
        });
        *out = 100.0 - 100.0 / (1.0 + gain / loss);
    }
    result
}

/// Computes the distance from each observation to its lower Bollinger Band:
/// the 20-observation mean minus two sample standard deviations.
///
/// # Arguments
/// - `values`: Observations in chronological order.
///
/// # Returns
/// One signed distance per observation, in the same units as `values`. The
/// first 19 positions are `NaN`; a negative distance means the observation is
/// below the band.
pub fn lower_band_distance(values: &[f64]) -> Vec<f64> {
    let mut result = vec![f64::NAN; values.len()];
    for (out, window) in result.iter_mut().skip(19).zip(values.windows(20)) {
        let mean = window.iter().sum::<f64>() / 20.0;
        let variance = window
            .iter()
            .map(|value| (value - mean).powi(2))
            .sum::<f64>()
            / 19.0;
        *out = window[19] - (mean - 2.0 * variance.sqrt());
    }
    result
}

/// Computes a simple rolling average of true range over up to 14 bars.
///
/// # Arguments
/// - `bars`: Bars in chronological order. The first bar uses its own close
///   as the previous close when computing true range.
///
/// # Returns
/// One ATR value per bar, expressed as a percentage of that bar's close. The
/// first 13 bars use all available ranges rather than waiting for a full window.
pub fn atr_percent(bars: &[Bar]) -> Vec<f64> {
    let ranges: Vec<_> = bars
        .iter()
        .enumerate()
        .map(|(i, bar)| {
            let previous = i.checked_sub(1).map_or(bar.close, |i| bars[i].close);
            (bar.high - bar.low)
                .max((bar.high - previous).abs())
                .max((bar.low - previous).abs())
        })
        .collect();
    bars.iter()
        .enumerate()
        .map(|(i, bar)| {
            let window = &ranges[i.saturating_sub(13)..=i];
            100.0 * (window.iter().sum::<f64>() / window.len() as f64) / bar.close
        })
        .collect()
}
