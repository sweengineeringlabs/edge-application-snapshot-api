//! # edge-domain-snapshot
//!
//! The `Snapshot` port contract — point-in-time aggregate state capture for event replay optimisation.

#![deny(unsafe_code)]
#![warn(missing_docs)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod api;

pub use api::MemorySnapshotStore;
pub use api::NoopSnapshot;
pub use api::SnapshotAggregateIdRequest;
pub use api::SnapshotAggregateIdResponse;
pub use api::SnapshotError;
pub use api::SnapshotLoadRequest;
pub use api::SnapshotLoadResponse;
pub use api::SnapshotSaveRequest;
pub use api::SnapshotVersionRequest;
pub use api::SnapshotVersionResponse;

// Promoted from saf:: -- these are api/-declared port traits/types this crate
// exposed only via saf:: upstream; api:: is this repo's only surface, so they
// move here unchanged (same symbol, same declaration site in api/).
pub use api::Snapshot;
pub use api::SnapshotStore;
pub use api::SnapshotSvc;
