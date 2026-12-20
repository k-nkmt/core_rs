use super::TableLeafOutcomes;
use crate::core::budget::Budget;
use crate::core::outcome::RowOutcome;

impl TableLeafOutcomes {
    pub(crate) fn unchecked(outcomes: Vec<Vec<RowOutcome>>) -> Self {
        Self {
            outcomes,
            _permit: Budget::default()
                .reserve_working(0)
                .expect("a zero working reservation always succeeds"),
        }
    }
}
