//! Model repositories and their shared accounting transaction boundary.

use super::models::{
    Order, OrderSide, OrderStatus, OrderType, Portfolio, PortfolioSnapshot, Position,
    PositionSnapshot, Trade, TradeStatus,
};
use super::{BacktestError, Result};

/// Raw CRUD operations. Use the services for coordinated accounting changes.
pub trait CrudRepository<T> {
    type Query: Default + PartialEq;

    /// Zero requests a generated ID; positive IDs must be unique.
    fn create(&self, record: T) -> Result<T>;
    fn get(&self, id: u64) -> Result<T>;
    /// Replace a record, preserving its ID.
    fn update(&self, id: u64, record: T) -> Result<T>;
    fn delete(&self, id: u64) -> Result<T>;
    fn list(&self, query: &Self::Query, offset: usize, limit: usize) -> Result<Vec<T>>;

    fn get_all(&self, query: &Self::Query) -> Result<Vec<T>> {
        self.list(query, 0, usize::MAX)
    }

    fn find(&self, query: &Self::Query) -> Result<T> {
        if query == &Self::Query::default() {
            return Err(BacktestError::InvalidInput(
                "find requires query parameters",
            ));
        }
        self.list(query, 0, 1)?
            .pop()
            .ok_or(BacktestError::InvalidInput("record not found"))
    }

    fn count(&self, query: &Self::Query) -> Result<usize>;
    fn exists(&self, query: &Self::Query) -> Result<bool>;
}

pub trait OrderRepository: CrudRepository<Order, Query = OrderQuery> {}
pub trait TradeRepository: CrudRepository<Trade, Query = TradeQuery> {}
pub trait PositionRepository: CrudRepository<Position, Query = PositionQuery> {}
pub trait PortfolioRepository: CrudRepository<Portfolio, Query = PortfolioQuery> {}
pub trait PositionSnapshotRepository:
    CrudRepository<PositionSnapshot, Query = PositionSnapshotQuery>
{
}
pub trait PortfolioSnapshotRepository:
    CrudRepository<PortfolioSnapshot, Query = PortfolioSnapshotQuery>
{
}

/// Matches the order type without constraining its prices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderKind {
    Market,
    Limit,
    Stop,
    StopLimit,
}

impl From<OrderType> for OrderKind {
    fn from(value: OrderType) -> Self {
        match value {
            OrderType::Market { .. } => Self::Market,
            OrderType::Limit { .. } => Self::Limit,
            OrderType::Stop { .. } => Self::Stop,
            OrderType::StopLimit { .. } => Self::StopLimit,
        }
    }
}

#[derive(Default, Debug, PartialEq)]
pub struct OrderQuery {
    pub id: Option<u64>,
    pub external_id: Option<String>,
    pub portfolio_id: Option<u64>,
    pub position: Option<Vec<u64>>,
    pub order_side: Option<OrderSide>,
    pub order_type: Option<OrderKind>,
    pub status: Option<OrderStatus>,
    pub price: Option<f64>,
    pub amount: Option<f64>,
    pub target_symbol: Option<String>,
    pub trading_symbol: Option<String>,
    pub order_by_created_at_asc: bool,
}

#[derive(Default, Debug, PartialEq)]
pub struct TradeQuery {
    pub portfolio_id: Option<u64>,
    pub status: Option<TradeStatus>,
    pub target_symbol: Option<String>,
    pub trading_symbol: Option<String>,
    pub order_id: Option<u64>,
    pub opened_at_gte: Option<i64>,
}

#[derive(Default, Debug, PartialEq)]
pub struct PositionQuery {
    pub id: Option<u64>,
    pub symbol: Option<String>,
    pub portfolio: Option<u64>,
    pub order_id: Option<u64>,
    pub amount: Option<f64>,
    pub amount_gt: Option<f64>,
    pub amount_gte: Option<f64>,
    pub amount_lt: Option<f64>,
    pub amount_lte: Option<f64>,
}

#[derive(Default, Debug, PartialEq)]
pub struct PortfolioQuery {
    pub id: Option<u64>,
    pub identifier: Option<String>,
    pub market: Option<String>,
    pub position: Option<u64>,
}

#[derive(Default, Debug, PartialEq)]
pub struct PortfolioSnapshotQuery {
    pub portfolio_id: Option<u64>,
    pub created_at: Option<i64>,
    pub created_at_gt: Option<i64>,
    pub created_at_gte: Option<i64>,
    pub created_at_lt: Option<i64>,
    pub created_at_lte: Option<i64>,
}

#[derive(Default, Debug, PartialEq)]
pub struct PositionSnapshotQuery {
    pub portfolio_id: Option<u64>,
    pub portfolio_snapshot: Option<u64>,
}

/// Dropping an uncommitted transaction rolls back writes across all six repositories.
pub trait RepositoryTransaction {
    fn commit(self: Box<Self>) -> Result<()>;
}

/// Repositories sharing a single store. Services borrow this interface, not a backend.
pub trait RepositoryProvider {
    fn begin(&self) -> Result<Box<dyn RepositoryTransaction + '_>>;
    fn orders(&self) -> &dyn OrderRepository;
    fn trades(&self) -> &dyn TradeRepository;
    fn positions(&self) -> &dyn PositionRepository;
    fn portfolios(&self) -> &dyn PortfolioRepository;
    fn position_snapshots(&self) -> &dyn PositionSnapshotRepository;
    fn portfolio_snapshots(&self) -> &dyn PortfolioSnapshotRepository;
}
