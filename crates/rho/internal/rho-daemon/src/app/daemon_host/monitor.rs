//! The protocol admits only local frontends. One draft per socket, consumed
//! on confirmation and discarded on a new preview or disconnect.

use std::{collections::HashMap, sync::Mutex};

use rho_protocol::{
    ConnectionId, ErrorCode, MonitorEnableParams, MonitorEnableResponse, MonitorGetParams,
    MonitorGetResponse, MonitorPreview, MonitorValidateParams, MonitorValidateResponse, RpcError,
};
use uuid::Uuid;

use crate::usage_limits::cliproxyapi::{stale, Setup, Snapshot, Validated};

#[derive(Default)]
pub(super) struct Drafts(Mutex<HashMap<ConnectionId, Draft>>);

enum Draft {
    Preparing(Uuid),
    Preview(String, Setup),
    Ready(String, Validated),
}

impl Drafts {
    pub(super) fn discard(&self, owner: ConnectionId) {
        self.0.lock().unwrap().remove(&owner);
    }

    fn finish(&self, owner: ConnectionId, id: Uuid, draft: Draft) -> Result<(), RpcError> {
        let mut drafts = self.0.lock().unwrap();
        if !matches!(drafts.get(&owner), Some(Draft::Preparing(current)) if *current == id) {
            return Err(stale());
        }
        drafts.insert(owner, draft);
        Ok(())
    }

    pub(super) async fn get(
        &self,
        owner: ConnectionId,
        params: MonitorGetParams,
    ) -> Result<MonitorGetResponse, RpcError> {
        let id = Uuid::new_v4();
        self.0.lock().unwrap().insert(owner, Draft::Preparing(id));
        let snapshot = Snapshot::inspect().await?;
        let mut result = MonitorGetResponse::new(snapshot.state(), snapshot.base.clone(), None);
        if let Some(address) = params.address {
            if snapshot.base.is_none() {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "set up CLIProxyAPI inference before previewing monitoring",
                ));
            }
            let setup = Setup::prepare(snapshot, &address)?;
            result.preview = Some(MonitorPreview::new(
                setup.destination().into(),
                id.to_string(),
            ));
            self.finish(owner, id, Draft::Preview(id.to_string(), setup))?;
        }
        Ok(result)
    }

    pub(super) async fn validate(
        &self,
        owner: ConnectionId,
        params: MonitorValidateParams,
    ) -> Result<MonitorValidateResponse, RpcError> {
        let id = Uuid::new_v4();
        let Some(Draft::Preview(preview, setup)) =
            self.0.lock().unwrap().insert(owner, Draft::Preparing(id))
        else {
            return Err(stale());
        };
        if preview != params.preview {
            return Err(stale());
        }
        let tested = match setup.validate(params.key).await? {
            Ok(tested) => tested,
            Err(reason) => return Ok(MonitorValidateResponse::Failed { reason }),
        };
        let result = MonitorValidateResponse::Ready {
            validation: id.to_string(),
            eligible: tested.eligible,
            skipped: tested.skipped,
        };
        self.finish(owner, id, Draft::Ready(id.to_string(), tested))?;
        Ok(result)
    }

    pub(super) async fn enable(
        &self,
        owner: ConnectionId,
        params: MonitorEnableParams,
    ) -> Result<MonitorEnableResponse, RpcError> {
        let Some(Draft::Ready(validation, tested)) = self.0.lock().unwrap().remove(&owner) else {
            return Err(stale());
        };
        if params.validation != validation {
            return Err(stale());
        }
        tested.enable().await
    }
}
