use serde::{Deserialize, Serialize};

use super::Position;

/// Holding linked to one portfolio capture, even for equal timestamps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PositionSnapshot {
    pub id: u64,
    pub portfolio_snapshot_id: u64,
    pub created_at: i64,
    pub position: Position,
}

impl std::ops::Deref for PositionSnapshot {
    type Target = Position;
    fn deref(&self) -> &Position {
        &self.position
    }
}
