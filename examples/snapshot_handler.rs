//! Runnable example: `SnapshotSvc` -- a `Service<SnapshotStore>` in this domain's vocabulary --
//! pairs a concrete `SnapshotStore` with a concrete `Handler` into one object, giving a caller
//! both surfaces (direct save/load, or `Handler`-style dispatch) without tracking two separate
//! collaborators.
//!
//! Neither `edge-application-snapshot-api` nor `edge-application-service-api` ever implements
//! `SnapshotSvc`/`Service`, `SnapshotStore`'s save/load, or `Handler::execute` themselves -- all
//! three, and the actual connection between `SnapshotStore` and `Handler` (here:
//! `SnapshotPersistenceHandler::execute` saving through the injected store, and reading
//! `ctx.observer` on every call), are this example's own code, exactly as a real consumer's
//! would be. See edge-application issue #150.
//!
//! Run with: `cargo run -p edge-application-snapshot-api --example snapshot_handler`

#![allow(clippy::expect_used)]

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
    SnapshotLoadRequest, SnapshotLoadResponse, SnapshotSaveRequest, SnapshotStore,
    SnapshotVersionRequest, SnapshotVersionResponse,
};
use edge_security_runtime::SecurityContext;
use parking_lot::RwLock;

#[derive(Debug, Clone)]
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

struct SnapshotPersistenceRequest {
    snapshot: OrderSnap,
}
impl edge_application_handler_api::Request for SnapshotPersistenceRequest {}

struct SnapshotPersistenceResponse {
    saved: bool,
}
impl edge_application_handler_api::Response for SnapshotPersistenceResponse {}

/// Holds its own reference to the same snapshot store `SnapshotSvc` pairs it with. The actual
/// connection -- `execute()` saving into the store, and reading `ctx.observer` -- lives here,
/// never in `edge-application-snapshot-api`.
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

/// Pairs the snapshot store and handler into one object for callers to hold.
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

#[tokio::main]
async fn main() {
    println!("=== SnapshotSvc — one object pairing a concrete SnapshotStore and Handler ===\n");

    let snapshot_store = Arc::new(LocalOrderSnapshotStore {
        snapshots: RwLock::new(HashMap::new()),
    });
    let handler = Arc::new(SnapshotPersistenceHandler {
        snapshot_store: Arc::clone(&snapshot_store),
    });
    let service = SnapshotPersistenceSvc {
        snapshot_store: Arc::clone(&snapshot_store),
        handler,
    };

    let security = SecurityContext::unauthenticated();
    let bus = DirectCommandBus;
    let observer = StdObserveFactory::noop_observer_context();
    let ctx = HandlerContext {
        security: &security,
        commands: &bus,
        observer: observer.as_ref(),
    };

    println!("[0] service.handler().execute({{ aggregate_id: \"order-1\", version: 5 }})  -- via Handler");
    let save_resp = service
        .handler()
        .execute(HandlerExecutionRequest {
            req: SnapshotPersistenceRequest {
                snapshot: OrderSnap {
                    aggregate_id: "order-1".to_string(),
                    version: 5,
                },
            },
            ctx: &ctx,
        })
        .await
        .expect("save should succeed");
    println!("[3] service.handler().execute() reports saved = {}\n", save_resp.saved);

    println!("[0] service.port().load({{ aggregate_id: \"order-1\" }})  -- direct SnapshotStore access");
    let loaded = service
        .port()
        .load(SnapshotLoadRequest { id: &"order-1".to_string() })
        .await
        .expect("load should succeed");
    println!(
        "[3] service.port() returned {:?}\n",
        loaded.snapshot.map(|s| s.version)
    );

    println!("Conclusion: SnapshotPersistenceSvc gives a caller ONE object reaching both surfaces —");
    println!("service.port() for direct SnapshotStore access, service.handler() for Handler-style");
    println!("dispatch — without snapshot-api itself implementing Service, SnapshotSvc, SnapshotStore,");
    println!("or Handler::execute. The connection between them (execute() saving through the store,");
    println!("reading ctx.observer) is entirely this example's own code, exactly as a real consumer's");
    println!("would be.");
}
