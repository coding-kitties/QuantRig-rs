use std::{cell::RefCell, collections::VecDeque, sync::Arc};

use parquet::data_type::{DoubleType, Int64Type};
use parquet::file::writer::SerializedFileWriter;
use parquet::schema::parser::parse_message_type;
use quantrig_rs::app::{BacktestDateRange, BacktestError, Bar, Result, Universe};
use quantrig_rs::domain::backtesting::DataProvider;
use quantrig_rs::domain::market_data::{OhlcvBar, OhlcvDataProvider, TickerSource};
use quantrig_rs::infrastructure::data_providers::{
    BarFileFormat, BarInterval, BarVendor, CoinbaseTickerSource, CsvOhlcvDataProvider,
    HttpTransport, InMemoryOhlcvDataProvider, UrlOhlcvDataProvider, VendorOhlcvDataProvider,
};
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
