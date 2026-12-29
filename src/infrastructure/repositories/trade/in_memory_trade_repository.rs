use super::super::crud::{Memory, Store};
use crate::domain::Result;
use crate::domain::models::Trade;
use crate::domain::repositories::{CrudRepository, TradeQuery, TradeRepository};
use std::rc::Rc;

#[derive(Default)]
pub struct InMemoryTradeRepository(pub(in crate::infrastructure::repositories) Rc<Memory>);

impl InMemoryTradeRepository {
    pub fn new() -> Self {
        Self::default()
    }
}

impl TradeRepository for InMemoryTradeRepository {}

impl CrudRepository<Trade> for InMemoryTradeRepository {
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
