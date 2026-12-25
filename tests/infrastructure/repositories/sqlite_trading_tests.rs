use std::path::Path;

use quantrig_rs::app::{
    App, AppConfig, BacktestError, Execution, OrderRequest, OrderSide, OrderType, TradingStorage,
    create_app,
};
use quantrig_rs::domain::repositories::{OrderRepository, PositionRepository, TradeLotRepository};
use rusqlite::Connection;
use tempfile::tempdir;

fn sqlite_app(path: &Path) -> App {
    create_app(AppConfig {
        trading_storage: TradingStorage::Sqlite { path: path.into() },
        ..AppConfig::default()
    })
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
fn reopening_restores_pending_fifo_allocations_and_accounting() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session.sqlite3");
    let app = sqlite_app(&path);
    assert!(!path.exists());
    let mut session = app.trading_session("EUR", 200.0).unwrap();
    assert!(path.is_file());
    let buy = session
        .orders()
        .submit(order(OrderSide::Buy, 2.0, 1))
        .unwrap();
    session.orders().fill(buy, fill(2.0, 2)).unwrap();
    let sell = session
        .orders()
        .submit(order(OrderSide::Sell, 2.0, 3))
        .unwrap();
    session.orders().fill(sell, fill(1.0, 4)).unwrap();
    let portfolio = session.portfolio().clone();
    drop(session);
    drop(app);

    let app = sqlite_app(&path);
    assert!(app.trading_session("USD", 200.0).is_err());
    let mut resumed = app.trading_session("EUR", 200.0).unwrap();
    let repos = resumed.repositories();
    assert_eq!(resumed.portfolio(), &portfolio);
    assert_eq!(repos.position("BTC").unwrap().reserved_quantity, 1.0);
    assert_eq!(repos.trade(buy).unwrap().available_quantity(), 0.0);
    assert_eq!(
        repos
            .pending_orders()
            .map(|order| order.id)
            .collect::<Vec<_>>(),
        [sell]
    );
    resumed.orders().fill(sell, fill(1.0, 5)).unwrap();
    assert_eq!(resumed.portfolio().available_cash, 197.0);
    assert_eq!(resumed.portfolio().realized_pnl, -3.0);
    assert_eq!(
        resumed.repositories().trade(buy).unwrap().closed_at,
        Some(5)
    );
    assert_eq!(
        resumed
            .orders()
            .submit(order(OrderSide::Buy, 1.0, 6))
            .unwrap(),
        sell + 1
    );
}

#[test]
fn failed_sqlite_transition_rolls_back_every_repository() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session.sqlite3");
    let app = sqlite_app(&path);
    let mut session = app.trading_session("EUR", 200.0).unwrap();
    let buy = session
        .orders()
        .submit(order(OrderSide::Buy, 2.0, 1))
        .unwrap();
    let before = session.portfolio().clone();
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_lot BEFORE INSERT ON trading_lots
         BEGIN SELECT RAISE(ABORT, 'test storage failure'); END;",
        )
        .unwrap();
    assert!(matches!(
        session.orders().fill(buy, fill(2.0, 2)),
        Err(BacktestError::TradingStorage(_))
    ));
    for current in [&session, &app.trading_session("EUR", 200.0).unwrap()] {
        let repos = current.repositories();
        assert_eq!(current.portfolio(), &before);
        assert_eq!(repos.order(buy).unwrap().filled_quantity, 0.0);
        assert_eq!(repos.position("BTC").unwrap().amount, 0.0);
        assert!(repos.trade(buy).is_none());
    }
}

#[test]
fn stale_session_cannot_overwrite_a_newer_order() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session.sqlite3");
    let app = sqlite_app(&path);
    let mut first = app.trading_session("EUR", 200.0).unwrap();
    let mut stale = app.trading_session("EUR", 200.0).unwrap();
    let buy = first
        .orders()
        .submit(order(OrderSide::Buy, 2.0, 1))
        .unwrap();
    assert!(matches!(
        stale.orders().submit(order(OrderSide::Buy, 1.0, 1)),
        Err(BacktestError::TradingStorage(_))
    ));
    assert!(stale.repositories().order(buy).is_none());
    let resumed = app.trading_session("EUR", 200.0).unwrap();
    assert_eq!(
        resumed.repositories().order(buy).unwrap().request.quantity,
        2.0
    );
}
