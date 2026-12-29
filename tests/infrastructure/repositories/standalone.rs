use super::{create_portfolio, order, sqlite_container};
use quantrig_rs::app::{Order, OrderSide, Portfolio, PortfolioSnapshot, Position, Trade};
use quantrig_rs::domain::repositories::{
    CrudRepository, OrderKind, OrderQuery, PortfolioQuery, PortfolioSnapshotQuery, PositionQuery,
    PositionSnapshotQuery, TradeQuery,
};
use quantrig_rs::infrastructure::repositories::{
    InMemoryPortfolioRepository, Repositories, SqlitePortfolioRepository,
};
use tempfile::tempdir;

#[test]
fn dedicated_portfolio_repositories_work_independently_and_through_the_domain_contract() {
    use quantrig_rs::domain::repositories::PortfolioRepository;

    fn rename(repo: &dyn PortfolioRepository, id: u64) {
        let mut account = repo.get(id).unwrap();
        account.identifier = "renamed".into();
        repo.update(id, account).unwrap();
    }

    let dir = tempdir().unwrap();
    let path = dir.path().join("portfolio.sqlite");
    let memory = InMemoryPortfolioRepository::new();
    let sqlite = SqlitePortfolioRepository::open(&path).unwrap();
    let account = memory
        .create(Portfolio::new("original", "EUR", 500.0, "example").unwrap())
        .unwrap();
    sqlite.create(account.clone()).unwrap();
    rename(&sqlite, account.id);
    drop(sqlite);
    let shared = Repositories::open_sqlite(&path).unwrap();
    assert_eq!(
        shared.portfolios().get(account.id).unwrap().identifier,
        "renamed"
    );
    assert_eq!(memory.get(account.id).unwrap(), account);
    rename(&memory, account.id);
    assert_eq!(
        memory.delete(account.id).unwrap(),
        shared.portfolios().delete(account.id).unwrap()
    );
}

#[test]
fn detached_crud_and_relationship_queries_match_across_stores() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("standalone.sqlite");
    for db in [
        Repositories::in_memory(),
        Repositories::open_sqlite(&path).unwrap(),
    ] {
        let mut account = db
            .portfolios()
            .create(Portfolio::new("Primary", "eur", 500.0, "example").unwrap())
            .unwrap();
        account.identifier = "Updated".into();
        db.portfolios().update(account.id, account.clone()).unwrap();
        let mut position = Position::new("btc", 2.0, 80.0).unwrap();
        position.portfolio_id = account.id;
        position.id = 42;
        let mut position = db.positions().create(position).unwrap();
        position.set_net(-2.0, 75.0).unwrap();
        db.positions()
            .update(position.id, position.clone())
            .unwrap();
        assert_eq!(
            db.portfolios()
                .find(&PortfolioQuery {
                    identifier: Some("UPDATED".into()),
                    market: Some("example".into()),
                    position: Some(42),
                    ..Default::default()
                })
                .unwrap(),
            account
        );

        let mut entry = Order::new(order(OrderSide::Short, 2.0, 3), "EUR");
        entry.position_id = position.id;
        entry.portfolio_id = account.id;
        entry.id = 13;
        let mut entry = db.orders().create(entry).unwrap();
        entry.details.external_id = Some("external".into());
        db.orders().update(entry.id, entry.clone()).unwrap();
        let query = PositionQuery {
            order_id: Some(13),
            portfolio: Some(account.id),
            amount_gte: Some(-2.0),
            amount_lt: Some(0.0),
            ..Default::default()
        };
        assert_eq!(db.positions().find(&query).unwrap(), position);
        assert!(
            !db.positions()
                .exists(&PositionQuery {
                    amount_gt: Some(-2.0),
                    ..query
                })
                .unwrap()
        );

        let mut trade = db.trades().create(Trade::from_order(&entry, 3)).unwrap();
        assert_ne!(trade.id, trade.opening_order_id);
        trade.strategy_id = Some("strategy".into());
        db.trades().update(trade.id, trade.clone()).unwrap();
        assert_eq!(
            db.trades()
                .find(&TradeQuery {
                    order_id: Some(entry.id),
                    opened_at_gte: Some(3),
                    portfolio_id: Some(account.id),
                    ..Default::default()
                })
                .unwrap(),
            trade
        );
        let mut snapshot = db
            .portfolio_snapshots()
            .create(PortfolioSnapshot::capture(0, 5, &account, [&position], 0.0, 500.0).unwrap())
            .unwrap();
        snapshot.total_value = 510.0;
        db.portfolio_snapshots()
            .update(snapshot.id, snapshot.clone())
            .unwrap();
        assert_eq!(
            db.portfolio_snapshots()
                .find(&PortfolioSnapshotQuery {
                    portfolio_id: Some(account.id),
                    created_at_gt: Some(4),
                    created_at_lte: Some(5),
                    ..Default::default()
                })
                .unwrap(),
            snapshot
        );
        let mut holding = db
            .position_snapshots()
            .create(snapshot.position_snapshots[0].clone())
            .unwrap();
        holding.position.set_net(0.0, 0.0).unwrap();
        db.position_snapshots()
            .update(holding.id, holding.clone())
            .unwrap();
        assert_eq!(
            db.position_snapshots()
                .find(&PositionSnapshotQuery {
                    portfolio_id: None,
                    portfolio_snapshot: Some(snapshot.id)
                })
                .unwrap(),
            holding
        );

        assert_eq!(db.position_snapshots().delete(holding.id).unwrap(), holding);
        assert_eq!(
            db.portfolio_snapshots().delete(snapshot.id).unwrap(),
            snapshot
        );
        assert_eq!(db.trades().delete(trade.id).unwrap(), trade);
        assert_eq!(db.orders().delete(entry.id).unwrap(), entry);
        assert_eq!(db.positions().delete(position.id).unwrap(), position);
        assert_eq!(db.portfolios().delete(account.id).unwrap(), account);
        assert!(db.portfolios().get(account.id).is_err());
        assert!(db.positions().update(position.id, position).is_err());
        assert!(db.orders().delete(entry.id).is_err());
    }
}

#[test]
fn order_filters_apply_before_ordering_and_paging() {
    let dir = tempdir().unwrap();
    for db in [
        Repositories::in_memory(),
        Repositories::open_sqlite(dir.path().join("pages.sqlite")).unwrap(),
    ] {
        let orders = db.orders();
        for (symbol, time, side) in [
            ("BTC", 1, OrderSide::Buy),
            ("ETH", 3, OrderSide::Buy),
            ("BTC", 3, OrderSide::Buy),
            ("ETH", 4, OrderSide::Sell),
        ] {
            let mut request = order(side, 1.0, time);
            request.symbol = symbol.into();
            orders.create(Order::new(request, "EUR")).unwrap();
        }
        let mut query = OrderQuery {
            order_side: Some(OrderSide::Buy),
            order_type: Some(OrderKind::Limit),
            ..Default::default()
        };
        assert_eq!(orders.count(&query).unwrap(), 3);
        assert_eq!(orders.find(&query).unwrap().id, 3);
        assert_eq!(
            orders
                .list(&query, 1, 2)
                .unwrap()
                .iter()
                .map(|o| o.id)
                .collect::<Vec<_>>(),
            [2, 1]
        );
        assert!(orders.list(&query, 3, 1).unwrap().is_empty());
        query.order_by_created_at_asc = true;
        assert_eq!(orders.find(&query).unwrap().id, 1);
        let mut copy = orders.get(1).unwrap();
        assert!(orders.create(copy.clone()).is_err());
        copy.id = 2;
        assert!(orders.update(1, copy).is_err());
        let mut invalid = orders.get(1).unwrap();
        invalid.request.quantity = f64::NAN;
        assert!(orders.update(1, invalid).is_err());
        assert_eq!(orders.get(1).unwrap().request.quantity, 1.0);
        assert!(orders.get(0).is_err());
        assert!(orders.find(&OrderQuery::default()).is_err());
    }
}

#[test]
fn sqlite_reopens_without_reusing_deleted_ids() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("detached.sqlite");
    let container = sqlite_container(&dir.path().join("managed.sqlite"));
    let id = create_portfolio(&container);
    let orders = container.order_service(id).unwrap();
    orders.submit(order(OrderSide::Buy, 1.0, 1)).unwrap();
    let db = Repositories::open_sqlite(&path).unwrap();
    let mut detached = Order::new(order(OrderSide::Sell, 2.0, 3), "EUR");
    detached.id = u64::MAX - 2;
    db.orders().create(detached.clone()).unwrap();
    db.orders()
        .create(Order::new(order(OrderSide::Buy, 1.0, 2), "EUR"))
        .unwrap();
    db.orders().delete(u64::MAX - 1).unwrap();
    drop(db);
    let db = Repositories::open_sqlite(&path).unwrap();
    assert_eq!(db.orders().get(detached.id).unwrap(), detached);
    let next = Order::new(order(OrderSide::Buy, 2.0, 4), "EUR");
    assert_eq!(db.orders().create(next.clone()).unwrap().id, u64::MAX);
    assert!(db.orders().create(next).is_err());
    assert_eq!(orders.all().unwrap().len(), 1);
    assert_eq!(
        container
            .portfolio_service()
            .unwrap()
            .get(id)
            .unwrap()
            .reserved_cash,
        40.0
    );
}
