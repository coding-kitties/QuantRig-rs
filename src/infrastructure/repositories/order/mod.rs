pub mod in_memory_order_repository;
pub mod sqlite_order_repository;
pub use in_memory_order_repository::InMemoryOrderRepository;
pub use sqlite_order_repository::SqliteOrderRepository;

use super::crud::{Collection, Memory, Record};
use crate::domain::{models::Order, repositories::OrderQuery};
use std::cell::RefCell;

impl Record for Order {
    const KIND: &'static str = "orders";
    type Query = OrderQuery;
    fn collection(memory: &Memory) -> &RefCell<Collection<Self>> {
        &memory.orders
    }
    fn id(&self) -> u64 {
        self.id
    }
    fn assign_id(&mut self, id: u64) {
        self.id = id;
    }
}
