use std::path::Path;

use quantrig_rs::app::{
    AppConfig, AppContainer, BacktestError, Execution, OrderRequest, OrderSide, OrderType,
    Portfolio, TradingStorage,
};
use rusqlite::Connection;
use tempfile::tempdir;

mod standalone;

fn sqlite_container(path: &Path) -> AppContainer {
    AppContainer::from_config(AppConfig {
        trading_storage: TradingStorage::Sqlite { path: path.into() },
        ..AppConfig::default()
    })
}

fn create_portfolio(container: &AppContainer) -> u64 {
    container
        .portfolio_service()
        .unwrap()
        .create(Portfolio::new("main", "EUR", 200.0, "TEST").unwrap())
        .unwrap()
        .id
}

fn order(side: OrderSide, quantity: f64, created_at: i64) -> OrderRequest {
    OrderRequest {
        symbol: "BTC".into(),
        side,
        order_type: OrderType::Limit { price: 40.0 },
        quantity,
        created_at,
    }
}

fn fill(quantity: f64, timestamp: i64) -> Execution {
    Execution {
        quantity,
        price: 40.0,
        fee: 1.0,
        timestamp,
    }
}

#[test]
fn duplicate_identifier_creates_only_one_portfolio() {
    use quantrig_rs::domain::repositories::PortfolioQuery;
    use quantrig_rs::infrastructure::repositories::Repositories;

    let dir = tempdir().unwrap();
    let path = dir.path().join("accounts.sqlite");
    let container = sqlite_container(&path);
    let id = create_portfolio(&container);
    let other = sqlite_container(&path);
    assert_eq!(create_portfolio(&other), id);
    let duplicate = Portfolio::new("main", "EUR", 500.0, "TEST").unwrap();
    assert!(
        other
            .portfolio_service()
            .unwrap()
            .create(duplicate)
            .is_err()
    );
    let db = Repositories::open_sqlite(&path).unwrap();
    assert_eq!(
        db.portfolios().count(&PortfolioQuery::default()).unwrap(),
        1
    );
    assert_eq!(db.portfolios().get(id).unwrap().available_cash, 200.0);
}

#[test]
fn reopening_restores_pending_fifo_allocations_and_accounting() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session.sqlite3");
    let container = sqlite_container(&path);
    assert!(!path.exists());
    let id = create_portfolio(&container);
    assert!(path.is_file());
    let orders = container.order_service(id).unwrap();
    let buy = orders.submit(order(OrderSide::Buy, 2.0, 1)).unwrap();
    orders.fill(buy, fill(2.0, 2)).unwrap();
    let sell = orders.submit(order(OrderSide::Sell, 2.0, 3)).unwrap();
    orders.fill(sell, fill(1.0, 4)).unwrap();
    let portfolio = container.portfolio_service().unwrap().get(id).unwrap();
    drop(container);

    let container = sqlite_container(&path);
    let portfolios = container.portfolio_service().unwrap();
    let positions = container.position_service(id).unwrap();
    let trades = container.trade_service(id).unwrap();
    let orders = container.order_service(id).unwrap();
    assert_eq!(portfolios.get(id).unwrap(), portfolio);
    assert_eq!(
        positions.get("BTC").unwrap().unwrap().reserved_quantity,
        1.0
    );
    assert_eq!(trades.get(buy).unwrap().unwrap().available_quantity(), 0.0);
    assert_eq!(
        orders
            .pending()
            .unwrap()
            .into_iter()
            .map(|order| order.id)
            .collect::<Vec<_>>(),
        [sell]
    );
    orders.fill(sell, fill(1.0, 5)).unwrap();
    assert_eq!(portfolios.get(id).unwrap().available_cash, 197.0);
    assert_eq!(portfolios.get(id).unwrap().realized_pnl, -3.0);
    assert_eq!(trades.get(buy).unwrap().unwrap().closed_at, Some(5));
    assert_eq!(
        orders.submit(order(OrderSide::Buy, 1.0, 6)).unwrap(),
        sell + 1
    );
}

#[test]
fn failed_sqlite_transition_rolls_back_every_repository() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session.sqlite3");
    let container = sqlite_container(&path);
    let id = create_portfolio(&container);
    let orders = container.order_service(id).unwrap();
    let buy = orders.submit(order(OrderSide::Buy, 2.0, 1)).unwrap();
    let before = container.portfolio_service().unwrap().get(id).unwrap();
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_lot BEFORE INSERT ON repository_records WHEN NEW.kind = 'trades'
         BEGIN SELECT RAISE(ABORT, 'test storage failure'); END;",
        )
        .unwrap();
    assert!(matches!(
        orders.fill(buy, fill(2.0, 2)),
        Err(BacktestError::TradingStorage(_))
    ));
    for current in [&container, &sqlite_container(&path)] {
        assert_eq!(
            current.portfolio_service().unwrap().get(id).unwrap(),
            before
        );
        assert_eq!(
            current
                .order_service(id)
                .unwrap()
                .get(buy)
                .unwrap()
                .filled_quantity,
            0.0
        );
        assert_eq!(
            current
                .position_service(id)
                .unwrap()
                .get("BTC")
                .unwrap()
                .unwrap()
                .amount,
            0.0
        );
        assert!(
            current
                .trade_service(id)
                .unwrap()
                .get(buy)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn sqlite_handles_see_each_others_committed_orders_and_reservations() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session.sqlite3");
    let container = sqlite_container(&path);
    let id = create_portfolio(&container);
    let other = sqlite_container(&path);
    let first = container.order_service(id).unwrap();
    let second = other.order_service(id).unwrap();
    assert!(second.all().unwrap().is_empty());
    let buy = first.submit(order(OrderSide::Buy, 2.0, 1)).unwrap();
    assert_eq!(second.get(buy).unwrap().request.quantity, 2.0);
    let another = second.submit(order(OrderSide::Buy, 1.0, 1)).unwrap();
    assert_ne!(buy, another);
    assert_eq!(first.get(another).unwrap().request.quantity, 1.0);
    assert_eq!(first.pending().unwrap().len(), 2);
    assert_eq!(
        container
            .portfolio_service()
            .unwrap()
            .get(id)
            .unwrap()
            .reserved_cash,
        120.0
    );
    first.cancel(buy, 2).unwrap();
    assert_eq!(second.pending().unwrap(), [second.get(another).unwrap()]);
    assert_eq!(
        other
            .portfolio_service()
            .unwrap()
            .get(id)
            .unwrap()
            .reserved_cash,
        40.0
    );
}

#[test]
fn both_stores_capture_equal_timestamp_changes_and_restore_linked_holdings() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("history.sqlite");
    let memory = AppContainer::from_config(AppConfig {
        trading_storage: TradingStorage::InMemory,
        ..Default::default()
    });
    let sqlite = sqlite_container(&path);
    let id = create_portfolio(&memory);
    assert_eq!(create_portfolio(&sqlite), id);
    for container in [&memory, &sqlite] {
        let orders = container.order_service(id).unwrap();
        let buy = orders.submit(order(OrderSide::Buy, 2.0, 1)).unwrap();
        orders.fill(buy, fill(1.0, 1)).unwrap();
        orders.cancel(buy, 1).unwrap();
        let mut other = order(OrderSide::Short, 1.0, 2);
        other.symbol = "ETH".into();
        let short = orders.submit(other).unwrap();
        orders.fill(short, fill(1.0, 3)).unwrap();
    }
    drop(sqlite);
    let reopened = sqlite_container(&path);
    let snapshots = reopened.portfolio_snapshot_service(id).unwrap();
    let holdings = reopened.position_snapshot_service(id).unwrap();
    let history = snapshots.all().unwrap();
    assert_eq!(
        memory
            .portfolio_snapshot_service(id)
            .unwrap()
            .all()
            .unwrap(),
        history
    );
    assert_eq!(
        memory.position_snapshot_service(id).unwrap().all().unwrap(),
        holdings.all().unwrap()
    );
    assert_eq!(history.len(), 5);
    assert_eq!(
        (
            history[0].pending_value,
            history[1].pending_value,
            history[2].pending_value
        ),
        (80.0, 40.0, 0.0)
    );
    assert_eq!(history[1].unallocated, 119.0);
    let last = snapshots.latest().unwrap().unwrap();
    assert_eq!((last.net_exposure(), last.gross_exposure()), (0.0, 80.0));
    assert_eq!(last.position_snapshots.len(), 3);
    assert!(
        last.position_snapshots
            .iter()
            .all(|p| p.portfolio_snapshot_id == last.id)
    );
    assert_eq!(holdings.for_symbol("btc").unwrap().len(), 5);
    assert_eq!(
        reopened
            .portfolio_service()
            .unwrap()
            .get(id)
            .unwrap()
            .total_trade_volume,
        80.0
    );
}

#[test]
fn failing_position_snapshot_rolls_back_account_and_history() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("rollback.sqlite");
    let container = sqlite_container(&path);
    let id = create_portfolio(&container);
    let orders = container.order_service(id).unwrap();
    let buy = orders.submit(order(OrderSide::Buy, 1.0, 1)).unwrap();
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_history BEFORE INSERT ON repository_records WHEN NEW.kind = 'position_snapshots'
         BEGIN SELECT RAISE(ABORT, 'snapshot failure'); END;",
        )
        .unwrap();
    assert!(matches!(
        orders.fill(buy, fill(1.0, 2)),
        Err(BacktestError::TradingStorage(_))
    ));
    for current in [&container, &sqlite_container(&path)] {
        assert_eq!(
            current
                .portfolio_snapshot_service(id)
                .unwrap()
                .all()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            current
                .position_snapshot_service(id)
                .unwrap()
                .all()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            current
                .portfolio_service()
                .unwrap()
                .get(id)
                .unwrap()
                .reserved_cash,
            40.0
        );
        assert!(
            current
                .trade_service(id)
                .unwrap()
                .get(buy)
                .unwrap()
                .is_none()
        );
    }
}
