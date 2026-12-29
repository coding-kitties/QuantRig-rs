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
| [`infrastructure/`](src/infrastructure/) | In-memory and SQLite trading repositories, data providers, and backtest engines. |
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
to run strategies independently. Identical source declarations and fetch
ranges share prepared data within that batch, not across unrelated runs.

Passing `&study` captures portfolio and position snapshots at the final
in-window bar of each UTC day, including the last partial day. To change the
interval for one run, pass a `RunConfiguration` instead:

```rust
use quantrig_rs::app::{RunConfiguration, SnapshotInterval};

let report = app.run_backtest(&strategy, RunConfiguration {
    study: &study,
    snapshot_interval: SnapshotInterval::EveryTransaction,
})?;
```

`EveryTransaction` captures each settled fill, not its temporary reservation.
`StrategyIteration` captures every in-window bar. Both built-in engines return
`portfolio_snapshots` and `position_snapshots` alongside the equity curve.
Portfolio snapshots include marked equity and linked holdings; exposure
methods use the long and short cost bases, not market prices.

`App` owns the `AppContainer`, which handles dependency wiring. The
backtesting module owns its engine and repository bindings. To customize
those bindings, use `App::with_backtesting` with a `BacktestingModule`
configured via `with_engine` or `with_trade_repository`.
The default engine creates a fresh trade repository for each simulation, even
when reusing the same container or backtester. This repository records the
strategy-facing fills; order and portfolio accounting live in a separate
set of run-local repositories. `Backtester::new` and `Backtester::with_engine` still work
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

`App` handles configuration and backtesting. For standalone trading, build
an `AppContainer` directly. Resolve services there, not through `App`:

```rust
use quantrig_rs::app::{AppContainer, Execution, OrderRequest, OrderSide, OrderType, Portfolio};

let container = AppContainer::new();
let portfolio = container.portfolio_service()?.create(
    Portfolio::new("main", "EUR", 1_000.0, "TEST")?
)?;
let orders = container.order_service(portfolio.id)?;
let buy = orders.submit(OrderRequest {
    symbol: "BTC".into(),
    side: OrderSide::Buy,
    order_type: OrderType::Limit { price: 100.0 },
    quantity: 2.0,
    created_at: 1,
})?;
orders.fill(buy, Execution {
    quantity: 1.0,
    price: 99.0,
    fee: 0.5,
    timestamp: 2,
})?;
orders.cancel(buy, 3)?;
let position = container.position_service(portfolio.id)?.get("BTC")?;
```

Orders reserve cash or FIFO trade lots. Fills settle orders, trades,
positions, and cash together. Each `Execution` describes only newly filled
units and their fee in the portfolio's quote currency; it is not a cumulative
exchange update. Netting allows long or short holdings per symbol, not both.
`Position::hedged` can represent both legs for reporting, but the order
service still enforces netting. Use `process_bar` for standalone order matching against bars. The vector
engine still executes strategy signals at the signal bar's close, with no
fees or slippage. `TradeService` tracks stops and profit targets against
reported prices. `triggered_trades` reports available lots, but does not
submit exits. Live exchange reconciliation and hedge execution are not supported.

Backtests always use fresh in-memory repositories. Standalone services default
to SQLite and open `trading.sqlite3` in the working directory on first use.
To set a different database path:

```rust
use quantrig_rs::app::{AppConfig, AppContainer, TradingStorage};

let container = AppContainer::from_config(AppConfig {
    trading_storage: TradingStorage::Sqlite { path: "paper.sqlite3".into() },
    ..AppConfig::default()
});
let portfolios = container.portfolio_service()?;
```

Set `trading_storage: TradingStorage::InMemory` for storage scoped to the container's
lifetime. Both stores support multiple portfolios. Creating the same identifier
with matching market, quote currency and initial funding returns the existing
account. Conflicting settings are rejected. Each order transition reads current
balances and commits all changes, including snapshots, in one transaction.

Standalone services capture all holdings, including quote cash, on each
accounting transition (reservations, fills and releases). Without a market
feed, standalone `total_value` uses cash plus signed remaining cost basis.
Read `container.portfolio_snapshot_service(portfolio.id)?.latest()?` or iterate
`container.position_snapshot_service(portfolio.id)?.for_symbol("BTC")?`. Captures preserve commit
order even when timestamps coincide.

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

## Standalone CRUD repositories

Use `Repositories::in_memory()` or `Repositories::open_sqlite("records.sqlite3")`
to manage records directly. Opening the same SQLite file exposes the same
records as the configured container. Direct writes bypass settlement and do not cascade to
related collections. Use the services for accounting changes.

Each model has its own domain trait and two public implementations. For
example, a consumer can accept `&dyn PortfolioRepository` and use either
`InMemoryPortfolioRepository::new()` or `SqlitePortfolioRepository::open(path)`.
Import `CrudRepository` to call its methods directly on a concrete repository.
Use the shared `Repositories` factory for cross-model queries in memory;
independently constructed memory repositories do not share records.

```rust
use quantrig_rs::app::Position;
use quantrig_rs::domain::repositories::PositionQuery;
use quantrig_rs::infrastructure::repositories::Repositories;

let db = Repositories::in_memory();
let positions = db.positions();
let saved = positions.create(Position::new("BTC", 2.0, 80.0)?)?;
let mut holding = positions.get(saved.id)?;
holding.set_net(1.0, 40.0)?;
positions.update(saved.id, holding)?;
let query = PositionQuery { amount_gt: Some(0.0), ..Default::default() };
let first_page = positions.list(&query, 0, 20)?;
positions.delete(saved.id)?;
```

The same operations plus `get_all`, `find`, `count` and `exists` are available
on `orders()`, `trades()`, `positions()`, `portfolios()`, `position_snapshots()`
and `portfolio_snapshots()`. An ID of zero requests a generated ID. Updates
replace the entire record without changing its ID. Missing records and
duplicate IDs return errors.

Use the [typed queries](src/domain/repositories.rs) to combine filters.
`list(query, offset, limit)` pages after filtering and ordering. Orders sort
newest first unless `order_by_created_at_asc` is set, with business fields
and ID breaking ties. Other collections sort by ascending ID.

## Algorithm examples

The [trend-following showcase](examples/algorithm_examples/strategies_showcase/01_trend_following/)
contains EMA crossover (20/50), RSI/EMA rebound (RSI 21, EMA 10), and trend
pullback (EMA 8/21 with MACD, RSI, Bollinger Bands, and ATR). Each declares
the same indexed price source, so the batch loads it once. The offline demo
also runs [daily confirmation](examples/algorithm_examples/strategies_showcase/01_trend_following/multi_timeframe.rs):
it trades two-hour EMA momentum only when the last two completed daily
closes are rising. Daily candles come from groups of twelve two-hour bars.
After fetching Cargo dependencies once, the example can run offline:

```sh
cargo run --offline --example trend_following
cargo test --offline --all-targets
```

### Use real market data

Run the three reference strategies on historical BTC/EUR daily candles
from Coinbase Exchange (no API key), or on a local file:

```sh
cargo run --example trend_following -- --coinbase
cargo run --example trend_following -- --csv btc-eur.csv 1704067200 1719792000 1735689600 1d
```

The three CSV bounds are UTC Unix seconds: fetch start, first eligible
decision time, and last eligible decision time. The optional timeframe
defaults to `1d`; use `2h` for two-hour data. Rows are stamped at candle
open. Decisions occur at close, so the December 31 daily candle becomes
available at midnight on January 1. Supply a whole number of candle
intervals between fetch and study start for warm-up. CSV headers
are case-insensitive; supply `Timestamp` (or `Datetime`/`Date`), `Open`,
`High`, `Low`, `Close`, and `Volume`. Timestamps may be Unix seconds, RFC
3339, or a UTC date or datetime.

| Rust source | Input |
| --- | --- |
| `InMemoryOhlcvDataProvider` | `Vec<OhlcvBar>` (typed analogue of a dataframe source) |
| `InMemoryDatasetProvider` | Named candles, historical tickers or custom JSON observations |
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
the full CCXT exchange catalog. Yahoo uses unadjusted chart prices.

### Indexed strategy inputs

Use `add_data_provider` for a single feed already timestamped at decision
time. For open-stamped candles, register a named adapter and declare its
timeframe. The engine then executes at candle close, not at the open:

```rust
use quantrig_rs::app::{DataSource, DataType, TimeFrame};
use quantrig_rs::infrastructure::data_providers::CsvOhlcvDataProvider;

let mut prices = DataSource::new(
    "prices", study.universe.clone(), DataType::Ohlcv(TimeFrame::Hour),
);
prices.warmup_window = 24;
app.add_ohlcv_provider("prices", CsvOhlcvDataProvider::new("btc-eur.csv"))?;
app.set_execution_source(prices)?;
```

Override `Strategy::data_sources` to declare additional `DataSource` values.
They may use different instruments and timeframes, but only the study
instrument trades. Without an explicit execution source or default feed,
the finest matching declared candle series drives the strategy.
`register_data_provider(id, priority, provider)` accepts implementations of
`domain::data_provider::DataProvider`. Lower priorities win, then earlier
registrations. Set `data_provider_identifier` to pin a particular provider.

In `generate_signals_with_data`, take `data.at(bar.timestamp)` for each
vector row. In `generate_intents_with_data` and event-driven calls, the view
is already capped at the decision time. `ohlcv(id)` returns closed candles
only, optionally limited to `warmup_window`. `ticker_for(&universe)` prefers
historical quotes and otherwise uses the finest candle's open until it
closes. `custom(id)` uses publication time (`available_at`), not observation
time. Live `TickerSource` requests never run inside historical simulations.

`DataProviderIndex` builds hash lookups by ID, market, pair and timeframe.
Prepared histories use binary search and borrowed slices. For explicit reuse
across date ranges, `PreparedMarketDataContext` accepts a payload byte budget
and reports hits, misses, builds, evictions and oversized entries. Its cache
is in memory, not on disk. `MissingDataPolicy::Reject` checks a regular
candle grid anchored at the fetch start; the default allows gaps without
inventing prices. See the [provider tests](tests/infrastructure/data_providers/providers_tests.rs)
for a complete multi-source strategy in both backtest modes.

### Defining a confluence strategy

Implement `ConfluenceScoringStrategy` on a struct holding your parameters.
The [EMA crossover definition](examples/algorithm_examples/strategies_showcase/01_trend_following/ema_crossover/mod.rs)
declares its schedule, sources, sizing, indicators and cards. Pass the struct
directly to `app.run_backtest(&strategy, &study)`; no engine construction or
manual source attachment is needed.

```rust
ConfluenceScoreConfig::new("long_entry")
    .side(SignalSide::OpenLong)
    .rule("cross", IndicatorRule::new("ema-crossovers", "crossed-above")
        .greater_than(0.0)
        .group_weight("primary", 1.0))
    .group_threshold("primary", 1.0)
```

`Schedule::every(frame)` selects the study instrument's matching candle
series. Declare one position size, e.g. `PositionSize::percentage("BTC", 20.0)`
for 20%. The framework validates the definition and builds a fresh scoring
engine per run. `IndicatorExecution::Precompute` runs once over the full
history: calculations must be causal at each row. Secondary indicators use
this mode and align by completed candle time, not row index. The default
`PerBar` mode recalculates on the visible execution prefix.

The showcase checks reference signal summaries and fills. Protective exits
and trailing peaks use closes, not intrabar prices.
