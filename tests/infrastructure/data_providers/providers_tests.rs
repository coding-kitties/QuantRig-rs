use std::{cell::RefCell, collections::VecDeque, sync::Arc};

use parquet::data_type::{DoubleType, Int64Type};
use parquet::file::writer::SerializedFileWriter;
use parquet::schema::parser::parse_message_type;
use quantrig_rs::app::{BacktestDateRange, BacktestError, Bar, Result, Universe};
use quantrig_rs::domain::backtesting::DataProvider;
use quantrig_rs::domain::data_provider::{
    CustomDataPoint, DataProvider as DatasetProvider, DataSet, DataSource, DataType,
    MissingDataPolicy, Ticker, TimeFrame,
};
use quantrig_rs::domain::market_data::{OhlcvBar, OhlcvDataProvider, TickerSource};
use quantrig_rs::infrastructure::data_providers::InMemoryDatasetProvider;
use quantrig_rs::infrastructure::data_providers::{
    BarFileFormat, BarInterval, BarVendor, CoinbaseTickerSource, CsvOhlcvDataProvider,
    HttpTransport, InMemoryOhlcvDataProvider, UrlOhlcvDataProvider, VendorOhlcvDataProvider,
};
use quantrig_rs::services::market_data::PreparedMarketDataContext;
use quantrig_rs::services::market_data::{DataProviderIndex, DataProviderService};
use url::Url;

fn universe() -> Universe {
    Universe {
        market: "TEST".into(),
        symbol: "BTC".into(),
        trading_symbol: "EUR".into(),
    }
}

fn range(start: i64, end: i64) -> BacktestDateRange {
    BacktestDateRange::new(start, end).unwrap()
}

fn candle(timestamp: i64) -> OhlcvBar {
    OhlcvBar {
        timestamp,
        open: 10.0,
        high: 12.0,
        low: 9.0,
        close: 11.0,
        volume: 1.0,
    }
}

struct Candles;
impl DatasetProvider for Candles {
    fn has_data(&self, source: &DataSource) -> bool {
        source.time_frame().is_some()
    }
    fn get_data(&self, _: &DataSource, _: BacktestDateRange) -> Result<DataSet> {
        Ok(DataSet::Ohlcv(vec![candle(120), candle(60), candle(0)]))
    }
}

#[test]
fn priority_pin_and_finest_frame_lookup_preserve_pair_and_market() -> Result<()> {
    let mut catalog = DataProviderIndex::default();
    catalog.add("backup", 20, Candles)?;
    catalog.add("first", 1, Candles)?;
    catalog.add("second", 1, Candles)?;
    let mut slow = DataSource::for_universe(universe(), TimeFrame::Hour);
    slow.data_provider_identifier = Some("backup".into());
    let fast = DataSource::for_universe(universe(), TimeFrame::Minute);
    let index = catalog.index_data_providers(&[slow.clone(), fast.clone(), fast.clone()])?;
    assert_eq!(index.get_all().count(), 2);
    assert_eq!(index.provider_id(&fast.identifier), Some("first"));
    assert_eq!(index.provider_id(&slow.identifier), Some("backup"));
    assert_eq!(index.ohlcv("btc", "EUR", None, None), Some(&fast));
    assert_eq!(
        index.ohlcv("BTC", "EUR", Some("test"), Some(TimeFrame::Hour)),
        Some(&slow)
    );
    assert!(index.ohlcv("BTC", "USD", None, None).is_none());
    assert!(index.ohlcv("BTC", "EUR", Some("OTHER"), None).is_none());
    slow.data_provider_identifier = Some("unknown".into());
    assert!(catalog.index_data_providers(&[slow]).is_err());
    Ok(())
}

#[test]
fn open_prices_are_visible_before_closes_and_lookback_is_bounded() -> Result<()> {
    let mut catalog = DataProviderIndex::default();
    catalog.add("feed", 0, Candles)?;
    let mut source = DataSource::new("bars", universe(), DataType::Ohlcv(TimeFrame::Minute));
    source.warmup_window = 2;
    source.missing_data_policy = MissingDataPolicy::Reject;
    let index = catalog.index_data_providers(&[source])?;
    let prepared = DataProviderService::prepare_backtest_data(&index, range(120, 180))?;
    assert!(prepared.at(59).ohlcv("bars")?.is_empty());
    assert_eq!(prepared.at(59).ticker_for(&universe())?.last, 10.0);
    assert_eq!(prepared.at(60).ohlcv("bars")?, [candle(0)]);
    assert_eq!(prepared.at(119).at(180).ohlcv("bars")?, [candle(0)]);
    assert_eq!(prepared.at(180).ohlcv("bars")?, [candle(60), candle(120)]);
    assert_eq!(prepared.at(180).ticker("bars")?.last, 11.0);
    assert!(DataProviderService::prepare_backtest_data(&index, range(120, 240)).is_err());
    Ok(())
}

#[test]
fn cache_is_range_specific_and_eviction_preserves_borrowers() -> Result<()> {
    let mut catalog = DataProviderIndex::default();
    catalog.add("feed", 0, Candles)?;
    let sources = [DataSource::new(
        "bars",
        universe(),
        DataType::Ohlcv(TimeFrame::Minute),
    )];
    let mut cache =
        PreparedMarketDataContext::new(&catalog, 2 * (size_of::<Bar>() + size_of::<OhlcvBar>()))?;
    let first = cache.prepare(&sources, range(0, 60))?;
    cache.prepare(&sources, range(0, 60))?;
    cache.prepare(&sources, range(60, 120))?;
    cache.prepare(&sources, range(0, 180))?;
    assert_eq!(first.at(60).ohlcv("bars")?, [candle(0)]);
    let stats = cache.stats();
    assert_eq!(
        (
            stats.hits,
            stats.misses,
            stats.evictions,
            stats.admission_rejections
        ),
        (1, 3, 1, 1)
    );
    Ok(())
}

#[test]
fn both_engines_share_inputs_and_respect_publication_and_execution_times() -> Result<()> {
    use quantrig_rs::app::{
        AppConfig, BacktestMode, BacktestWindow, Signal, Strategy, StrategyData, Study, create_app,
    };
    use std::cell::Cell;
    use std::rc::Rc;

    struct Feed(Rc<Cell<usize>>);
    impl DatasetProvider for Feed {
        fn has_data(&self, source: &DataSource) -> bool {
            source.identifier == "bars"
        }
        fn get_data(&self, _: &DataSource, range: BacktestDateRange) -> Result<DataSet> {
            self.0.set(self.0.get() + 1);
            assert_eq!(range.start(), 0);
            Ok(DataSet::Ohlcv(vec![
                candle(0),
                candle(60),
                candle(120),
                candle(180),
            ]))
        }
    }
    struct Multi;
    impl Strategy for Multi {
        fn name(&self) -> &str {
            "multi"
        }
        fn data_sources(&self) -> Vec<DataSource> {
            let mut bars = DataSource::new("bars", universe(), DataType::Ohlcv(TimeFrame::Minute));
            bars.warmup_window = 1;
            vec![
                bars,
                DataSource::new("quotes", universe(), DataType::Ticker),
                DataSource::new("news", universe(), DataType::Custom),
            ]
        }
        fn generate_signals(&self, _: &[Bar]) -> Result<Vec<Signal>> {
            panic!("multi-source hook required")
        }
        fn generate_signals_with_data(
            &self,
            bars: &[Bar],
            data: StrategyData<'_>,
        ) -> Result<Vec<Signal>> {
            let last = bars.last().unwrap().timestamp;
            assert_eq!(
                data.at(i64::MAX).custom("news")?.len(),
                usize::from(last >= 120)
            );
            bars.iter()
                .map(|bar| {
                    let view = data.at(bar.timestamp);
                    assert_eq!(view.ohlcv("bars")?, [candle(bar.timestamp - 60)]);
                    assert_eq!(view.ticker_for(&universe())?.bid, 7.0);
                    Ok(if view.custom("news")?.is_empty() {
                        Signal::Hold
                    } else {
                        Signal::OpenLong
                    })
                })
                .collect()
        }
    }

    let study = Study {
        name: "multi".into(),
        universe: universe(),
        initial_capital: 100.0,
        window: BacktestWindow {
            warmup_start: None,
            train_range: range(60, 180),
        },
    };
    for (backtest_mode, fill_time) in [
        (BacktestMode::Vector, 120),
        (BacktestMode::EventDriven, 180),
    ] {
        let mut app = create_app(AppConfig {
            backtest_mode,
            ..Default::default()
        });
        let calls = Rc::new(Cell::new(0));
        app.register_data_provider("feed", 0, Feed(calls.clone()))?;
        app.register_data_provider(
            "ticks",
            0,
            InMemoryDatasetProvider::new(
                "quotes",
                DataSet::Tickers(vec![Ticker {
                    timestamp: 60,
                    bid: 7.0,
                    ask: 8.0,
                    last: 7.5,
                }]),
            ),
        )?;
        app.register_data_provider(
            "events",
            0,
            InMemoryDatasetProvider::new(
                "news",
                DataSet::Custom(vec![CustomDataPoint {
                    timestamp: 30,
                    available_at: 120,
                    value: 1.into(),
                }]),
            ),
        )?;
        let reports = app.run_backtests(&[&Multi, &Multi], &study)?;
        assert_eq!(calls.get(), 1);
        for report in reports {
            assert_eq!(report.fills[0].timestamp, fill_time);
            assert_eq!(report.equity.len(), 3);
        }
    }
    Ok(())
}

struct Responses<'a> {
    requests: &'a RefCell<Vec<Url>>,
    bodies: RefCell<VecDeque<Vec<u8>>>,
}

impl HttpTransport for Responses<'_> {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>> {
        assert!(
            headers.is_empty(),
            "public endpoints should not send credentials"
        );
        self.requests.borrow_mut().push(Url::parse(url).unwrap());
        Ok(self
            .bodies
            .borrow_mut()
            .pop_front()
            .expect("unexpected request"))
    }
}

fn responses<const N: usize>(requests: &RefCell<Vec<Url>>, bodies: [Vec<u8>; N]) -> Responses<'_> {
    Responses {
        requests,
        bodies: RefCell::new(VecDeque::from(bodies)),
    }
}

#[test]
fn local_csv_sorts_utc_dates_and_preserves_warmup_without_exposing_future_bars() {
    let source = CsvOhlcvDataProvider::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/infrastructure/data_providers/bars.csv"
    ));
    let universe = universe();
    let first = 1_704_067_200;
    let data = DataProviderService::prepare(&source, &universe, range(first, first + 180)).unwrap();
    let bars = data
        .bars(&universe, range(first + 60, first + 60 + 1))
        .unwrap();
    assert_eq!(
        bars.iter().map(|bar| bar.timestamp).collect::<Vec<_>>(),
        [first, first + 60]
    );
    assert_eq!(data.ticker_at(first + 119).unwrap().last, 101.0);
    assert_eq!(
        data.ticker_at(first - 1).unwrap_err(),
        BacktestError::MarketData("ticker timestamp falls outside the prepared fetch range".into())
    );
    assert!(data.bars(&universe, range(first, first + 181)).is_err());
}

#[test]
fn url_sources_decode_csv_both_json_layouts_and_parquet() {
    let schema = Arc::new(parse_message_type(
        "message bars { REQUIRED INT64 timestamp; REQUIRED DOUBLE high; REQUIRED DOUBLE low; REQUIRED DOUBLE close; REQUIRED DOUBLE open; REQUIRED DOUBLE volume; }"
    ).unwrap());
    let mut parquet = Vec::new();
    {
        let mut writer =
            SerializedFileWriter::new(&mut parquet, schema, Default::default()).unwrap();
        let mut group = writer.next_row_group().unwrap();
        let mut timestamp = group.next_column().unwrap().unwrap();
        timestamp
            .typed::<Int64Type>()
            .write_batch(&[60], None, None)
            .unwrap();
        timestamp.close().unwrap();
        for value in [11.0, 9.0, 10.0, 9.5, 12.0] {
            let mut column = group.next_column().unwrap().unwrap();
            column
                .typed::<DoubleType>()
                .write_batch(&[value], None, None)
                .unwrap();
            column.close().unwrap();
        }
        group.close().unwrap();
        writer.close().unwrap();
    }
    for (format, body) in [
        (
            BarFileFormat::Csv,
            b"Timestamp,High,Low,Close,Open,Volume\n60,11,9,10,9.5,12\n".to_vec(),
        ),
        (
            BarFileFormat::Json,
            br#"[{"timestamp":60,"high":11,"low":9,"close":10,"open":9.5,"volume":12}]"#.to_vec(),
        ),
        (
            BarFileFormat::Json,
            br#"{"timestamp":[60],"high":[11],"low":[9],"close":[10],"open":[9.5],"volume":[12]}"#
                .to_vec(),
        ),
        (BarFileFormat::Parquet, parquet),
    ] {
        let requests = RefCell::default();
        let source = UrlOhlcvDataProvider::with_transport(
            "https://example.test/bars",
            format,
            responses(&requests, [body]),
        );
        let data = DataProviderService::prepare(&source, &universe(), range(0, 120)).unwrap();
        assert_eq!(
            data.history(),
            &[Bar {
                timestamp: 60,
                high: 11.0,
                low: 9.0,
                close: 10.0
            }]
        );
        assert_eq!(data.ohlcv_history()[0].open, 9.5);
        assert_eq!(data.ohlcv_history()[0].volume, 12.0);
        assert_eq!(requests.borrow().len(), 1);
    }
}

#[test]
fn coinbase_paginates_and_does_not_repeat_the_shared_boundary() {
    let requests = RefCell::default();
    let source = VendorOhlcvDataProvider::with_transport(
        BarVendor::Coinbase,
        BarInterval::Minute,
        responses(
            &requests,
            [
                br#"[[17940,9,11,10,10,1],[60,9,11,10,10,1]]"#.to_vec(),
                br#"[[18000,9,11,10,10,1],[17940,9,11,10,10,1],[60,9,11,10,10,1]]"#.to_vec(),
            ],
        ),
    );
    let data = DataProviderService::prepare(&source, &universe(), range(0, 18000)).unwrap();
    assert_eq!(
        data.history()
            .iter()
            .map(|bar| bar.timestamp)
            .collect::<Vec<_>>(),
        [60, 17940, 18000]
    );
    let requests = requests.borrow();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].path(), "/products/BTC-EUR/candles");
    assert!(
        requests[0]
            .query_pairs()
            .any(|(key, value)| key == "granularity" && value == "60")
    );
}

#[test]
fn yahoo_omits_empty_candles_but_rejects_misaligned_columns() {
    let requests = RefCell::default();
    let source = VendorOhlcvDataProvider::with_transport(
        BarVendor::Yahoo { ticker: "BTC-EUR".into() }, BarInterval::Day, responses(&requests, [
            br#"{"chart":{"result":[{"timestamp":[60,120],"indicators":{"quote":[{"high":[11,null],"low":[9,null],"close":[10,null],"open":[9.5,null],"volume":[12,0]}]}}]}}"#.to_vec(),
            br#"{"chart":{"result":[{"timestamp":[60,120],"indicators":{"quote":[{"high":[11],"low":[9,9],"close":[10,10],"open":[9.5,9.5],"volume":[12,12]}]}}]}}"#.to_vec(),
        ]),
    );
    assert_eq!(
        source.load_ohlcv(&universe(), range(0, 120)).unwrap().len(),
        1
    );
    assert!(matches!(
        source.load_ohlcv(&universe(), range(0, 120)),
        Err(BacktestError::MarketData(_))
    ));
    assert!(
        requests.borrow()[0]
            .query_pairs()
            .any(|(key, value)| key == "period2" && value == "121")
    );
}

#[test]
fn coinbase_ticker_preserves_real_bid_ask_and_last() {
    let requests = RefCell::default();
    let source = CoinbaseTickerSource::with_transport(responses(
        &requests,
        [br#"{"time":"2024-01-01T00:00:00Z","bid":"99","ask":"101","price":"100"}"#.to_vec()],
    ));
    let ticker = source.ticker(&universe()).unwrap();
    assert_eq!(
        (ticker.timestamp, ticker.bid, ticker.ask, ticker.last),
        (1_704_067_200, 99.0, 101.0, 100.0)
    );
    assert_eq!(requests.borrow()[0].path(), "/products/BTC-EUR/ticker");
}

#[test]
fn registered_sources_reject_duplicate_timestamps_and_invalid_prices() {
    let mut index = DataProviderIndex::default();
    let bar = OhlcvBar {
        timestamp: 60,
        open: 10.0,
        high: 10.0,
        low: 10.0,
        close: 10.0,
        volume: 1.0,
    };
    index
        .register("duplicates", InMemoryOhlcvDataProvider::new(vec![bar, bar]))
        .unwrap();
    assert!(
        index
            .register("duplicates", InMemoryOhlcvDataProvider::new(vec![bar]))
            .is_err()
    );
    index
        .register(
            "invalid",
            InMemoryOhlcvDataProvider::new(vec![OhlcvBar {
                volume: -1.0,
                ..bar
            }]),
        )
        .unwrap();
    let duplicate = index
        .prepare("duplicates", &universe(), range(0, 120))
        .err()
        .unwrap();
    assert_eq!(
        duplicate,
        BacktestError::MarketData("duplicate bar at timestamp 60".into())
    );
    assert!(matches!(
        index.prepare("invalid", &universe(), range(0, 120)),
        Err(BacktestError::MarketData(_))
    ));
}
