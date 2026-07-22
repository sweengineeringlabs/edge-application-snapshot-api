//! `SnapshotSvc` — a `Service<S>` where `S: SnapshotStore`, in this domain's vocabulary.

use edge_application_service_api::Service;

use crate::api::snapshot::traits::SnapshotStore;

/// Adds no behavior of its own — every `Service<S>` where `S: SnapshotStore` automatically
/// satisfies `SnapshotSvc` via the blanket impl below. Exists purely so `snapshot-api` and its
/// consumers can bound on a domain-recognizable name instead of the generic `Service` from
/// `edge-application-service-api`. See edge-application issue #150.
pub trait SnapshotSvc<S: SnapshotStore>: Service<S> {}

impl<S: SnapshotStore, T: Service<S>> SnapshotSvc<S> for T {}
