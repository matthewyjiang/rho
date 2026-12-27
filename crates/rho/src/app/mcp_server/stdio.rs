//! The stdio transport of `rho mcp serve`, which lets the calls it read
//! finish once its host closed stdin.

use std::{future::Future, sync::Arc, time::Duration};

use rmcp::{
    model::{GetExtensions, JsonRpcMessage},
    service::{RxJsonRpcMessage, TxJsonRpcMessage},
    transport::Transport,
    RoleServer, ServerHandler, ServiceExt,
};
use tokio::{sync::watch, time::Instant};

use crate::app::session_control::MAX_WAIT_SECS;

/// How long calls may run on after the end of input: longer than `wait`, the
/// slowest, and an end for a host that is gone.
const LAST_CALLS: Duration = Duration::from_secs(MAX_WAIT_SECS + 10);

/// Serves `service` over `inner` until its input ended and its calls finished.
pub(super) async fn serve<T>(service: impl ServerHandler, inner: T) -> anyhow::Result<()>
where
    T: Transport<RoleServer> + 'static,
{
    let running = Arc::new(watch::Sender::new(()));
    let transport = FinishCalls {
        inner,
        running: running.clone(),
        ends_by: None,
    };
    service.serve(transport).await?.waiting().await?;
    anyhow::ensure!(
        running.is_closed(),
        "stdin closed and a call was still running after {} s, so it got no answer",
        LAST_CALLS.as_secs()
    );
    Ok(())
}

/// `inner`, holding back its end of input while calls run, at most
/// [`LAST_CALLS`]: rmcp drops those still running 5 s after it.
struct FinishCalls<T> {
    inner: T,
    /// Every request carries a receiver, dropped with its handler.
    running: Arc<watch::Sender<()>>,
    ends_by: Option<Instant>,
}

impl<T: Transport<RoleServer>> Transport<RoleServer> for FinishCalls<T> {
    type Error = T::Error;

    fn send(
        &mut self,
        message: TxJsonRpcMessage<RoleServer>,
    ) -> impl Future<Output = Result<(), T::Error>> + Send + 'static {
        self.inner.send(message)
    }

    // rmcp drops this future whenever a call answers, and calls again.
    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleServer>> {
        if self.ends_by.is_none() {
            if let Some(mut message) = self.inner.receive().await {
                if let JsonRpcMessage::Request(call) = &mut message {
                    let running = self.running.subscribe();
                    call.request.extensions_mut().insert(running);
                }
                return Some(message);
            }
        }
        let end = || Instant::now() + LAST_CALLS;
        let ends_by = *self.ends_by.get_or_insert_with(end);
        let _ = tokio::time::timeout_at(ends_by, self.running.closed()).await;
        None
    }

    async fn close(&mut self) -> Result<(), T::Error> {
        self.inner.close().await
    }
}

#[cfg(test)]
#[path = "stdio_tests.rs"]
mod tests;
