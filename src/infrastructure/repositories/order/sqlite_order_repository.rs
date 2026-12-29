use super::super::crud::{Sqlite, Store};
use crate::domain::repositories::{CrudRepository, OrderQuery, OrderRepository};
use crate::domain::{Result, models::Order};
use std::{path::Path, rc::Rc};

pub struct SqliteOrderRepository(pub(in crate::infrastructure::repositories) Rc<Sqlite>);

impl SqliteOrderRepository {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self(Rc::new(Sqlite::open(path)?)))
    }
}

impl OrderRepository for SqliteOrderRepository {}

impl CrudRepository<Order> for SqliteOrderRepository {
    type Query = OrderQuery;
    fn create(&self, order: Order) -> Result<Order> {
        self.0.create(order)
    }
    fn get(&self, id: u64) -> Result<Order> {
        self.0.get(id)
    }
    fn update(&self, id: u64, order: Order) -> Result<Order> {
        self.0.update(id, order)
    }
    fn delete(&self, id: u64) -> Result<Order> {
        self.0.delete(id)
    }
    fn list(&self, query: &OrderQuery, offset: usize, limit: usize) -> Result<Vec<Order>> {
        self.0.list(query, offset, limit)
    }
    fn count(&self, query: &OrderQuery) -> Result<usize> {
        self.0.count::<Order>(query)
    }
    fn exists(&self, query: &OrderQuery) -> Result<bool> {
        self.0.exists::<Order>(query)
    }
}
