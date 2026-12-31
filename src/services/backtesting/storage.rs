use super::ExecutionTiming;
use crate::domain::backtesting::{
    BacktestResult, BacktestRunConfiguration, RunConfiguration, RunReport,
};
use crate::domain::{BacktestError, Result, models::Bar};
use crate::strategies::{Signal, Strategy};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};

/// Decisions are recorded at evaluation time, including holds and unfilled final signals.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignalRecord {
    pub timestamp: i64,
    pub signal: Signal,
}

fn error(e: impl std::fmt::Display) -> BacktestError {
    BacktestError::BacktestStorage(e.to_string())
}

fn path(dir: &Path, id: &str, kind: &str) -> Result<PathBuf> {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(error("invalid backtest identifier"));
    }
    Ok(dir.join(format!("{id}.{kind}.json.gz")))
}

fn read<T: DeserializeOwned>(file: &Path) -> Result<T> {
    let mut decoder = GzDecoder::new(BufReader::new(File::open(file).map_err(error)?));
    serde_json::from_reader(&mut decoder).map_err(error)
}

fn write<T: Serialize + ?Sized>(dir: &Path, id: &str, kind: &str, data: &T) -> Result<()> {
    fs::create_dir_all(dir).map_err(error)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(error)?;
    let mut encoder = GzEncoder::new(BufWriter::new(tmp.as_file_mut()), Compression::fast());
    serde_json::to_writer(&mut encoder, data).map_err(error)?;
    encoder.finish().map_err(error)?.flush().map_err(error)?;
    tmp.as_file().sync_all().map_err(error)?;
    tmp.persist(path(dir, id, kind)?).map_err(error)?;
    Ok(())
}

pub fn load_run_reports(dir: impl AsRef<Path>, id: &str) -> Result<Vec<RunReport>> {
    read(&path(dir.as_ref(), id, "reports")?)
}

pub fn load_signals(dir: impl AsRef<Path>, id: &str) -> Result<Vec<SignalRecord>> {
    read(&path(dir.as_ref(), id, "signals")?)
}

fn study_id(name: &str) -> String {
    format!("{:x}", Sha256::digest(name.as_bytes()))
}

/// Load a native study archive independently of the checkpoint directory.
pub fn load_study(dir: impl AsRef<Path>, name: &str) -> Result<Vec<BacktestResult>> {
    read(&path(dir.as_ref(), &study_id(name), "study")?)
}

/// Merge completed runs after workers have joined. Use a single writer per study.
/// An identical checkpoint ID replaces its previous result rather than duplicating it.
pub fn merge_study(dir: impl AsRef<Path>, runs: &[BacktestResult]) -> Result<()> {
    let name = &runs
        .first()
        .ok_or(BacktestError::InvalidInput("no study results to merge"))?
        .study_name;
    let dir = dir.as_ref();
    let id = study_id(name);
    let file = path(dir, &id, "study")?;
    let existing = if file.try_exists().map_err(error)? {
        load_study(dir, name)?
    } else {
        Vec::new()
    };
    let mut merged = std::collections::BTreeMap::new();
    for run in existing.iter().chain(runs) {
        if &run.study_name != name {
            return Err(BacktestError::InvalidInput("study names must match"));
        }
        let key = run.run_id.as_deref().ok_or(BacktestError::InvalidInput(
            "study archive requires runs with storage identifiers",
        ))?;
        merged.insert(key, run);
    }
    write(dir, &id, "study", &merged.into_values().collect::<Vec<_>>())
}

pub(super) struct RunStorage<'a> {
    settings: &'a BacktestRunConfiguration,
    id: Option<String>,
}

impl<'a> RunStorage<'a> {
    pub fn new(
        timing: ExecutionTiming,
        config: RunConfiguration<'a>,
        strategy: &dyn Strategy,
        bars: &[Bar],
    ) -> Self {
        let settings = config.settings;
        let id = (settings.backtest_storage_directory.is_some()
            || settings.signal_storage_directory.is_some())
        .then(|| {
            let mut hash = Sha256::new();
            hash.update(format!(
                "v5:{timing:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{}:{}:{:?}",
                config.study,
                strategy.checkpoint_key(),
                strategy.data_sources(),
                strategy.position_fraction(),
                strategy.long_rules(),
                strategy.scaling_rules(),
                settings.snapshot_interval,
                settings.dynamic_position_sizing,
                settings.fill_missing_data,
                settings.event_state_backend
            ));
            hash.update(format!(
                "{:?}",
                (
                    settings.hedge_mode,
                    strategy.strategy_metadata(),
                    strategy.fixed_amount(),
                    strategy.short_rules(),
                    settings.protective_orders,
                    &settings.trading_costs,
                    &settings.deposit_schedule
                )
            ));
            for bar in bars {
                hash.update(bar.timestamp.to_le_bytes());
                for value in [bar.high, bar.low, bar.close] {
                    hash.update(value.to_le_bytes());
                }
            }
            if let Some(candles) = config.candles {
                for candle in candles.iter().take(bars.len()) {
                    hash.update(candle.timestamp.to_le_bytes());
                    hash.update(candle.open.to_le_bytes());
                }
            }
            format!("{:x}", hash.finalize())
        });
        Self { settings, id }
    }

    pub fn resume(&self) -> Result<Option<BacktestResult>> {
        let (Some(dir), Some(id)) = (&self.settings.backtest_storage_directory, &self.id) else {
            return Ok(None);
        };
        if !self.settings.use_checkpoints || self.settings.capture_run_reports {
            return Ok(None);
        }
        if let Some(signals) = &self.settings.signal_storage_directory {
            if !path(signals, id, "signals")?.try_exists().map_err(error)? {
                return Ok(None);
            }
        }
        let file = path(dir, id, "checkpoint")?;
        if !file.try_exists().map_err(error)? {
            return Ok(None);
        }
        let result: BacktestResult = read(&file)?;
        if result.run_id.as_ref() != Some(id) {
            return Err(error("checkpoint identifier mismatch"));
        }
        Ok(Some(result))
    }

    pub fn save(
        &self,
        result: &mut BacktestResult,
        signals: Option<&[SignalRecord]>,
    ) -> Result<()> {
        let Some(id) = &self.id else { return Ok(()) };
        result.run_id = Some(id.clone());
        if let (Some(dir), Some(rows)) = (&self.settings.signal_storage_directory, signals) {
            write(dir, id, "signals", rows)?;
        }
        if let Some(dir) = &self.settings.backtest_storage_directory {
            if self.settings.persist_run_reports {
                write(dir, id, "reports", &result.run_reports)?;
            }
            // Publish completion last. Report retention is independent of checkpoints.
            if self.settings.use_checkpoints {
                let reports = std::mem::take(&mut result.run_reports);
                write(dir, id, "checkpoint", result)?;
                result.run_reports = reports;
            }
        }
        Ok(())
    }
}
