use super::super::crud::{Sqlite, Store};
use crate::domain::repositories::{CrudRepository, TradeQuery, TradeRepository};
use crate::domain::{Result, models::Trade};
use std::{path::Path, rc::Rc};

pub struct SqliteTradeRepository(pub(in crate::infrastructure::repositories) Rc<Sqlite>);

impl SqliteTradeRepository {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self(Rc::new(Sqlite::open(path)?)))
    }
}

impl TradeRepository for SqliteTradeRepository {}

impl CrudRepository<Trade> for SqliteTradeRepository {
    type Query = TradeQuery;
    fn create(&self, trade: Trade) -> Result<Trade> {
        self.0.create(trade)
    }
    fn get(&self, id: u64) -> Result<Trade> {
        self.0.get(id)
    }
    fn update(&self, id: u64, trade: Trade) -> Result<Trade> {
        self.0.update(id, trade)
    }
    fn delete(&self, id: u64) -> Result<Trade> {
        self.0.delete(id)
    }
    fn list(&self, query: &TradeQuery, offset: usize, limit: usize) -> Result<Vec<Trade>> {
        self.0.list(query, offset, limit)
    }
    fn count(&self, query: &TradeQuery) -> Result<usize> {
        self.0.count::<Trade>(query)
    }
    fn exists(&self, query: &TradeQuery) -> Result<bool> {
        self.0.exists::<Trade>(query)
    }
}
