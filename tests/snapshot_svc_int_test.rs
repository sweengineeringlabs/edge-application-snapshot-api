//! Integration test: `SnapshotSvc` (declared in
//! `main/src/api/snapshot/traits/snapshot_svc.rs`) is satisfied end-to-end by real, concrete
//! pairings -- proving both `edge_application_handler_api::Handler` (via `execute()`) and
//! `edge_application_snapshot_api::SnapshotStore` (via direct save/load) are reachable through
//! one paired object, and that the blanket impl over `edge_application_service_api::Service`
//! genuinely grants `SnapshotSvc<S>` for any qualifying pairing.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use edge_application_base_api::{DrainRequest, LogEmitRequest};
use edge_application_command_api::DirectCommandBus;
use edge_application_handler_api::{
    ExecutionRequest as HandlerExecutionRequest, Handler, HandlerContext, HandlerError,
};
use edge_application_observer_api::StdObserveFactory;
use edge_application_service_api::Service;
use edge_application_snapshot_api::{
    Snapshot, SnapshotAggregateIdRequest, SnapshotAggregateIdResponse, SnapshotError,
    SnapshotLoadRequest, SnapshotLoadResponse, SnapshotSaveRequest, SnapshotStore, SnapshotSvc,
    SnapshotVersionRequest, SnapshotVersionResponse,
};
use edge_security_runtime::SecurityContext;
use parking_lot::RwLock;

#[derive(Debug, Clone, PartialEq)]
struct OrderSnap {
    aggregate_id: String,
    version: u64,
}

impl Snapshot for OrderSnap {
    type AggregateId = String;

    fn aggregate_id(
        &self,
        _req: SnapshotAggregateIdRequest,
    ) -> Result<SnapshotAggregateIdResponse<'_, String>, SnapshotError> {
        Ok(SnapshotAggregateIdResponse {
            aggregate_id: &self.aggregate_id,
        })
    }

    fn version(&self, _req: SnapshotVersionRequest) -> Result<SnapshotVersionResponse, SnapshotError> {
        Ok(SnapshotVersionResponse {
            version: self.version,
        })
    }
}

struct LocalOrderSnapshotStore {
    snapshots: RwLock<HashMap<String, OrderSnap>>,
}

impl SnapshotStore for LocalOrderSnapshotStore {
    type AggregateId = String;
    type Snap = OrderSnap;

    fn save(
        &self,
        req: SnapshotSaveRequest<OrderSnap>,
    ) -> Pin<Box<dyn Future<Output = Result<(), SnapshotError>> + Send + '_>> {
        self.snapshots
            .write()
            .insert(req.snapshot.aggregate_id.clone(), req.snapshot);
        Box::pin(async move { Ok(()) })
    }

    fn load<'a>(
        &'a self,
        req: SnapshotLoadRequest<'a, String>,
    ) -> Pin<Box<dyn Future<Output = Result<SnapshotLoadResponse<OrderSnap>, SnapshotError>> + Send + 'a>>
    {
        let snapshot = self.snapshots.read().get(req.id).cloned();
        Box::pin(async move { Ok(SnapshotLoadResponse { snapshot }) })
    }
}

struct SnapshotLookupRequest {
    aggregate_id: String,
}
impl edge_application_handler_api::Request for SnapshotLookupRequest {}

struct SnapshotLookupResponse {
    snapshot: Option<OrderSnap>,
}
impl edge_application_handler_api::Response for SnapshotLookupResponse {}

struct SnapshotLookupHandler {
    snapshot_store: Arc<LocalOrderSnapshotStore>,
}

#[async_trait::async_trait]
impl Handler for SnapshotLookupHandler {
    type Request = SnapshotLookupRequest;
    type Response = SnapshotLookupResponse;

    async fn execute(
        &self,
        req: HandlerExecutionRequest<'_, SnapshotLookupRequest>,
    ) -> Result<SnapshotLookupResponse, HandlerError> {
        let loaded = self
            .snapshot_store
            .load(SnapshotLoadRequest {
                id: &req.req.aggregate_id,
            })
            .await
            .map_err(|e| HandlerError::ExecutionFailed(e.to_string()))?;
        Ok(SnapshotLookupResponse {
            snapshot: loaded.snapshot,
        })
    }
}

struct SnapshotPersistenceRequest {
    snapshot: OrderSnap,
}
impl edge_application_handler_api::Request for SnapshotPersistenceRequest {}

struct SnapshotPersistenceResponse {
    saved: bool,
}
impl edge_application_handler_api::Response for SnapshotPersistenceResponse {}

/// Genuinely reads `ctx.observer` on every call -- proof the composition gains real
/// application infra, not just that the types happen to line up.
struct SnapshotPersistenceHandler {
    snapshot_store: Arc<LocalOrderSnapshotStore>,
}

#[async_trait::async_trait]
impl Handler for SnapshotPersistenceHandler {
    type Request = SnapshotPersistenceRequest;
    type Response = SnapshotPersistenceResponse;

    async fn execute(
        &self,
        req: HandlerExecutionRequest<'_, SnapshotPersistenceRequest>,
    ) -> Result<SnapshotPersistenceResponse, HandlerError> {
        req.ctx
            .observer
            .drain(DrainRequest)
            .map_err(|e| HandlerError::ExecutionFailed(e.to_string()))?
            .drain
            .emit(LogEmitRequest {
                level: "INFO".to_string(),
                handler_id: "snapshot_persistence_handler".to_string(),
                message: "saving snapshot".to_string(),
            })
            .map_err(|e| HandlerError::ExecutionFailed(e.to_string()))?;

        self.snapshot_store
            .save(SnapshotSaveRequest {
                snapshot: req.req.snapshot,
            })
            .await
            .map_err(|e| HandlerError::ExecutionFailed(e.to_string()))?;
        Ok(SnapshotPersistenceResponse { saved: true })
    }
}

struct SnapshotLookupSvc {
    snapshot_store: Arc<LocalOrderSnapshotStore>,
    handler: Arc<SnapshotLookupHandler>,
}

impl Service<LocalOrderSnapshotStore> for SnapshotLookupSvc {
    type H = SnapshotLookupHandler;

    fn port(&self) -> &Arc<LocalOrderSnapshotStore> {
        &self.snapshot_store
    }

    fn handler(&self) -> &Arc<SnapshotLookupHandler> {
        &self.handler
    }
}

struct SnapshotPersistenceSvc {
    snapshot_store: Arc<LocalOrderSnapshotStore>,
    handler: Arc<SnapshotPersistenceHandler>,
}

impl Service<LocalOrderSnapshotStore> for SnapshotPersistenceSvc {
    type H = SnapshotPersistenceHandler;

    fn port(&self) -> &Arc<LocalOrderSnapshotStore> {
        &self.snapshot_store
    }

    fn handler(&self) -> &Arc<SnapshotPersistenceHandler> {
        &self.handler
    }
}

fn build_services_with_seeded_snapshot() -> (SnapshotLookupSvc, SnapshotPersistenceSvc) {
    let snapshot_store = Arc::new(LocalOrderSnapshotStore {
        snapshots: RwLock::new(HashMap::new()),
    });
    snapshot_store.snapshots.write().insert(
        "order-1".to_string(),
        OrderSnap {
            aggregate_id: "order-1".to_string(),
            version: 5,
        },
    );
    let lookup = SnapshotLookupSvc {
        snapshot_store: Arc::clone(&snapshot_store),
        handler: Arc::new(SnapshotLookupHandler {
            snapshot_store: Arc::clone(&snapshot_store),
        }),
    };
    let persistence = SnapshotPersistenceSvc {
        snapshot_store: Arc::clone(&snapshot_store),
        handler: Arc::new(SnapshotPersistenceHandler {
            snapshot_store: Arc::clone(&snapshot_store),
        }),
    };
    (lookup, persistence)
}

async fn run_lookup(
    svc: &SnapshotLookupSvc,
    aggregate_id: &str,
) -> Result<Option<OrderSnap>, HandlerError> {
    let security = SecurityContext::unauthenticated();
    let bus = DirectCommandBus;
    let observer = StdObserveFactory::noop_observer_context();
    let ctx = HandlerContext {
        security: &security,
        commands: &bus,
        observer: observer.as_ref(),
    };
    svc.handler()
        .execute(HandlerExecutionRequest {
            req: SnapshotLookupRequest {
                aggregate_id: aggregate_id.to_string(),
            },
            ctx: &ctx,
        })
        .await
        .map(|resp| resp.snapshot)
}

async fn run_persist(svc: &SnapshotPersistenceSvc, snapshot: OrderSnap) -> Result<bool, HandlerError> {
    let security = SecurityContext::unauthenticated();
    let bus = DirectCommandBus;
    let observer = StdObserveFactory::noop_observer_context();
    let ctx = HandlerContext {
        security: &security,
        commands: &bus,
        observer: observer.as_ref(),
    };
    svc.handler()
        .execute(HandlerExecutionRequest {
            req: SnapshotPersistenceRequest { snapshot },
            ctx: &ctx,
        })
        .await
        .map(|resp| resp.saved)
}

/// Generic over `SnapshotSvc<S>` specifically (not `Service<S>`) -- proves the blanket impl in
/// `snapshot_svc.rs` actually grants `SnapshotLookupSvc: SnapshotSvc<LocalOrderSnapshotStore>`,
/// not just `Service<LocalOrderSnapshotStore>`.
fn assert_snapshot_svc<S: SnapshotStore, T: SnapshotSvc<S>>(svc: &T) -> &Arc<S> {
    svc.port()
}

/// @covers: Service::handler
#[tokio::test]
async fn test_lookup_handler_execute_existing_snapshot_returns_entity_happy() {
    let (lookup, _persistence) = build_services_with_seeded_snapshot();
    let snapshot = run_lookup(&lookup, "order-1").await.unwrap();
    assert_eq!(
        snapshot,
        Some(OrderSnap {
            aggregate_id: "order-1".to_string(),
            version: 5,
        })
    );
}

/// @covers: Service::handler
#[tokio::test]
async fn test_lookup_handler_execute_missing_snapshot_returns_none_error() {
    let (lookup, _persistence) = build_services_with_seeded_snapshot();
    let snapshot = run_lookup(&lookup, "does-not-exist").await.unwrap();
    assert_eq!(snapshot, None);
}

/// @covers: Service::handler
#[tokio::test]
async fn test_persistence_handler_execute_new_snapshot_persists_and_reports_saved_happy() {
    let (_lookup, persistence) = build_services_with_seeded_snapshot();
    let saved = run_persist(
        &persistence,
        OrderSnap {
            aggregate_id: "order-2".to_string(),
            version: 1,
        },
    )
    .await
    .unwrap();
    assert!(saved);
}

/// @covers: Service::handler
#[tokio::test]
async fn test_persistence_handler_execute_repeated_saves_overwrite_previous_snapshot_edge() {
    let (_lookup, persistence) = build_services_with_seeded_snapshot();
    run_persist(
        &persistence,
        OrderSnap {
            aggregate_id: "order-1".to_string(),
            version: 6,
        },
    )
    .await
    .unwrap();
    run_persist(
        &persistence,
        OrderSnap {
            aggregate_id: "order-1".to_string(),
            version: 9,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        persistence
            .port()
            .snapshots
            .read()
            .get("order-1")
            .unwrap()
            .version,
        9
    );
}

/// @covers: Service::handler
#[tokio::test]
async fn test_persistence_handler_execute_zero_version_snapshot_still_saves_error() {
    let (_lookup, persistence) = build_services_with_seeded_snapshot();
    let saved = run_persist(
        &persistence,
        OrderSnap {
            aggregate_id: "order-fresh".to_string(),
            version: 0,
        },
    )
    .await
    .unwrap();
    assert!(saved);
    assert_eq!(
        persistence
            .port()
            .snapshots
            .read()
            .get("order-fresh")
            .unwrap()
            .version,
        0
    );
}

/// @covers: Service::port
#[tokio::test]
async fn test_lookup_and_persistence_svc_share_the_same_underlying_store_edge() {
    let (lookup, persistence) = build_services_with_seeded_snapshot();
    // saved only through PersistenceSvc's handler()...
    run_persist(
        &persistence,
        OrderSnap {
            aggregate_id: "order-3".to_string(),
            version: 2,
        },
    )
    .await
    .unwrap();
    // ...and visible through LookupSvc's handler(), proving both Service pairings share the SAME
    // underlying SnapshotStore instance, not two independent copies.
    let snapshot = run_lookup(&lookup, "order-3").await.unwrap();
    assert_eq!(
        snapshot,
        Some(OrderSnap {
            aggregate_id: "order-3".to_string(),
            version: 2,
        })
    );
}

/// @covers: SnapshotSvc
#[tokio::test]
async fn test_snapshot_svc_blanket_impl_grants_bound_from_service_edge() {
    let (lookup, _persistence) = build_services_with_seeded_snapshot();

    // proves SnapshotLookupSvc satisfies SnapshotSvc<LocalOrderSnapshotStore> specifically, via
    // the blanket impl -- not just Service<LocalOrderSnapshotStore>.
    let store = assert_snapshot_svc(&lookup);
    let loaded = store
        .load(SnapshotLoadRequest { id: &"order-1".to_string() })
        .await
        .unwrap();
    assert!(loaded.snapshot.is_some());
}
