# QuantRig-rs

QuantRig-rs is a standalone Rust backtesting library. QuantRig Python is the
reference for trading behavior and the application workflow, not a runtime
dependency.

## Architecture

| Layer | Responsibility |
| --- | --- |
| [`domain/`](src/domain/) | Study, market data, order, trade, position, and portfolio models, plus backtest contracts. No I/O. |
| [`strategies/`](src/strategies/) | Strategy contracts, shared strategy context/risk rules, and concrete strategies such as confluence scoring. |
| [`services/`](src/services/) | Backtest orchestration and simulated order, trade, and position accounting. |
| [`infrastructure/`](src/infrastructure/) | In-memory data and trading repositories, plus the vector backtest engine. |
| [`app/`](src/app/) | Public `App` entry point and Shaku-backed dependency wiring. |

Strategy-related code lives under `strategies/`; the app re-exports the
strategy API for convenience. Signal, intent, and decision-trace types also
live there; shared market bars and backtest result types remain in the domain.

## Running a backtest

Implement `strategies::Strategy` (also re-exported from `app`), create a
`Study`, and register a data provider on the application before running it:

```rust
use quantrig_rs::{AppConfig, create_app};
use quantrig_rs::infrastructure::data_providers::CsvOhlcvDataProvider;

let mut app = create_app(AppConfig::default());
app.add_data_provider(CsvOhlcvDataProvider::new("btc-eur.csv"))?;
let report = app.run_backtest(&strategy, &study)?;
```

The app loads data from its registered OHLCV provider using the study's
universe and window. Set `BacktestWindow::warmup_start` to fetch history
before the trading start. Use `app.run_backtests(&[&first, &second], &study)`
to run strategies independently against one load. The Rust app currently
accepts one provider per app; it does not do Python's provider-priority routing.

`App` owns the `AppContainer`, which handles dependency wiring. The
backtesting module owns its engine and repository bindings. To customize
those bindings, use `App::with_backtesting` with a `BacktestingModule`
configured via `with_engine` or `with_trade_repository`.
The default engine creates a fresh trade repository for each simulation, even
when reusing the same container or backtester. This repository records the
strategy-facing fills; order and portfolio accounting live in a separate
run-local ledger. `Backtester::new` and `Backtester::with_engine` still work
without a container.

See [the application integration tests](tests/app/backtesting.rs) for a complete strategy and
call site, and [the confluence tests](tests/strategies/confluence_scoring.rs) for the
score-card strategy. The engine supports one asset per study, fills at the
signal bar's close, and reports fills and equity without fees or slippage.
Earlier bars can warm up a strategy but cannot produce fills. This crate does
not include UI, tables, or charts.

### Event-driven backtests

The vector engine remains the default. For next-bar execution, opt in with
`create_app(AppConfig { backtest_mode: BacktestMode::EventDriven, ..AppConfig::default() })`.

At each in-window close, the event engine settles the previous bar's intent,
marks equity, then invokes the strategy with history through that bar and the
updated position. Strategy and risk intents execute at the next available
close, not the next open (bars have no open price). Warm-up bars feed indicator
history but do not place orders, and the final bar cannot generate a fill for
its own intent. This engine does not port Python's scheduling or multi-asset
orchestration.

## Simulating an order lifecycle

Use `App::trading_session` to work directly with the same accounting
services the vector engine uses:

```rust
use quantrig_rs::{AppConfig, create_app};
use quantrig_rs::app::{Execution, OrderRequest, OrderSide, OrderType};

let app = create_app(AppConfig::default());
let mut session = app.trading_session("EUR", 1_000.0)?;
let buy = session.orders().submit(OrderRequest {
    symbol: "BTC".into(),
    side: OrderSide::Buy,
    order_type: OrderType::Limit { price: 100.0 },
    quantity: 2.0,
    created_at: 1,
})?;
session.orders().fill(buy, Execution {
    quantity: 1.0,
    price: 99.0,
    fee: 0.5,
    timestamp: 2,
})?;
session.orders().cancel(buy, 3)?;
let position = session.positions().get("BTC");
```

Orders reserve cash or FIFO trade lots. Fills settle orders, trades,
positions, and cash together. Each `Execution` describes only newly filled
units and their fee in the portfolio's quote currency; it is not a cumulative
exchange update. Netting allows long or short holdings per symbol, not both.
Use `process_bar` for standalone order matching against bars. The vector
engine still executes strategy signals at the signal bar's close, with no
fees or slippage. Live exchange reconciliation, hedge mode, and per-trade
protective order management are outside this port.

Backtests always use fresh in-memory repositories. Standalone trading
sessions default to SQLite: `App::trading_session` opens `trading.sqlite3` in
the working directory only when requested. To set a different database path:

```rust
use quantrig_rs::{AppConfig, TradingStorage, create_app};

let app = create_app(AppConfig {
    trading_storage: TradingStorage::Sqlite { path: "paper.sqlite3".into() },
    ..AppConfig::default()
});
let session = app.trading_session("EUR", 1_000.0)?;
```

Set `trading_storage: TradingStorage::InMemory` for standalone sessions that
should start fresh and never persist. Each SQLite file holds one portfolio
and its orders, positions, and trade lots.
Reopen it with the same quote symbol and initial cash to resume pending orders
and their reservations. Each order transition commits all its accounting changes
in one SQLite transaction. If another handle updates the file, reopen before
writing from the older handle. Order changes still go through `session.orders()`;
`session.repositories()` exposes read-only repository interfaces.

See [the Rust service tests](tests/services/trading_services.rs) for scenarios adapted
from the Python framework's order, position, trade, and backtest order tests.
The [domain model tests](tests/domain/models/) check order state, trade
availability, signed positions, and portfolio cash. Tests are grouped
under `tests/` by the layer under test.

The Python domain test port covers behavior already present in Rust:
trading models, intraday backtest boundaries, and confluence scoring and
signal masks. It does not include Python-specific coercion, dataframe or
exchange adapters, saved bundles or reports, or unimplemented analytics
such as optimization, Monte Carlo analysis, and factor pipelines.

## Algorithm examples

The [trend-following showcase](examples/algorithm_examples/strategies_showcase/01_trend_following/)
contains EMA crossover (20/50), RSI/EMA rebound (RSI 21, EMA 10), and trend
pullback (EMA 8/21 with MACD, RSI, Bollinger Bands, and ATR). Run all three
against the same synthetic two-hour price series, with no market-data
downloads. After fetching Cargo dependencies once, the example can run offline:

```sh
cargo run --offline --example trend_following
cargo test --offline --all-targets
```

### Use real market data

The same showcase can fetch historical BTC/EUR daily candles from Coinbase
Exchange (no API key), or load them from a local file:

```sh
cargo run --example trend_following -- --coinbase
cargo run --example trend_following -- --csv btc-eur.csv 1704067200 1719792000 1735603200
```

The three CSV bounds are UTC Unix seconds: fetch start, study start, and end.
Include history before the study start for indicator warm-up. CSV headers
are case-insensitive; supply `Timestamp` (or `Datetime`/`Date`), `Open`,
`High`, `Low`, `Close`, and `Volume`. Timestamps may be Unix seconds, RFC
3339, or a UTC date or datetime.

| Rust source | Input |
| --- | --- |
| `InMemoryOhlcvDataProvider` | `Vec<OhlcvBar>` (typed analogue of a dataframe source) |
| `CsvOhlcvDataProvider` | Local CSV |
| `UrlOhlcvDataProvider` | Remote CSV, JSON records or columns, or Parquet |
| `VendorOhlcvDataProvider` | Coinbase Exchange or Yahoo Finance |
| `CoinbaseTickerSource` | Latest public Coinbase bid, ask, and last |

Each historical adapter implements `OhlcvDataProvider`.
The app prepares history internally. For lower-level use,
`App::prepare_market_data` explicitly loads, sorts, and validates history
for reuse with `Backtester`, and `DataProviderIndex` prepares sources
by ID. Prepared history
can also return a synthetic ticker as of a timestamp, using the last
available close for bid, ask, and last. Full candles remain available through
`ohlcv_history()`. The existing backtest engines consume a high/low/close
view and cannot read past their requested end through `DataProvider`.

Coinbase is the native equivalent of the public exchange path, not a port of
the full CCXT exchange catalog. Yahoo uses unadjusted chart prices. Providers
retain the vendor's bar timestamps (often the start of the candle). Use
completed candles and choose bounds accordingly. The service does not fill
missing intervals, write a disk cache, or concatenate separate timeframes.

Each example configures the shared `ConfluenceScoringStrategy` with indicator
outputs and score cards. The showcase checks signal summaries against the
reference counts on the demo series and uses the Rust vector engine for all
three strategies. Protective exits and trailing peaks use closes, not
intrabar prices; full fill and equity parity with Python's event-driven engine
is not claimed.
