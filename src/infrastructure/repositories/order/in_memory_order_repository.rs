use super::super::crud::{Memory, Store};
use crate::domain::Result;
use crate::domain::models::Order;
use crate::domain::repositories::{CrudRepository, OrderQuery, OrderRepository};
use std::rc::Rc;

#[derive(Default)]
pub struct InMemoryOrderRepository(pub(in crate::infrastructure::repositories) Rc<Memory>);

impl InMemoryOrderRepository {
    pub fn new() -> Self {
        Self::default()
    }
}

impl OrderRepository for InMemoryOrderRepository {}

impl CrudRepository<Order> for InMemoryOrderRepository {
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
