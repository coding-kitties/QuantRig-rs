pub mod in_memory_position_repository;
pub mod in_memory_position_snapshot_repository;
pub mod sqlite_position_repository;
pub mod sqlite_position_snapshot_repository;
pub use in_memory_position_repository::InMemoryPositionRepository;
pub use in_memory_position_snapshot_repository::InMemoryPositionSnapshotRepository;
pub use sqlite_position_repository::SqlitePositionRepository;
pub use sqlite_position_snapshot_repository::SqlitePositionSnapshotRepository;

use super::crud::{Collection, Memory, Record};
use crate::domain::models::{Position, PositionSnapshot};
use crate::domain::repositories::{PositionQuery, PositionSnapshotQuery};
use std::cell::RefCell;

impl Record for Position {
    const KIND: &'static str = "positions";
    type Query = PositionQuery;
    fn collection(memory: &Memory) -> &RefCell<Collection<Self>> {
        &memory.positions
    }
    fn id(&self) -> u64 {
        self.id
    }
    fn assign_id(&mut self, id: u64) {
        self.id = id;
    }
}

impl Record for PositionSnapshot {
    const KIND: &'static str = "position_snapshots";
    type Query = PositionSnapshotQuery;
    fn collection(memory: &Memory) -> &RefCell<Collection<Self>> {
        &memory.position_snapshots
    }
    fn id(&self) -> u64 {
        self.id
    }
    fn assign_id(&mut self, id: u64) {
        self.id = id;
    }
}
