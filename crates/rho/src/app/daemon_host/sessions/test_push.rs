//! Push doubles for the sessions' tests: a sender that records what it
//! would send, and one registered device with a fixed grace period.

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::app::push::{sender::Outgoing, PushContext, PushSender, Sent, Target};

#[derive(Default)]
pub(in crate::app::daemon_host::sessions) struct Recording {
    pub(in crate::app::daemon_host::sessions) sent: Mutex<Vec<String>>,
    pub(in crate::app::daemon_host::sessions) notify: tokio::sync::Notify,
}

impl PushSender for Recording {
    fn send(&self, outgoing: Outgoing) -> Pin<Box<dyn Future<Output = Sent> + Send + '_>> {
        self.sent.lock().unwrap().push(outgoing.body);
        self.notify.notify_one();
        Box::pin(std::future::ready(Sent::Delivered))
    }
}

/// One device registered for push, with a grace period of its `0`.
pub(in crate::app::daemon_host::sessions) struct OneDevice(
    pub(in crate::app::daemon_host::sessions) Duration,
);

impl PushContext for OneDevice {
    fn targets(&self) -> anyhow::Result<Vec<Target>> {
        Ok(vec![Target {
            device: "phone".to_owned(),
            token: "aabbccdd".to_owned(),
            environment: rho_protocol::PushEnvironment::Sandbox,
            key: "QxDul9iMwfCIpVdsd6sM9cOseX89lROcbIS1QpxZZio".to_owned(),
        }])
    }

    fn unregister(&self, _: &str, _: &str) -> anyhow::Result<()> {
        Ok(())
    }

    fn machine(&self) -> String {
        "devbox".to_owned()
    }

    fn grace(&self) -> Pin<Box<dyn Future<Output = Duration> + Send + '_>> {
        Box::pin(std::future::ready(self.0))
    }
}

pub(in crate::app::daemon_host::sessions) fn recording() -> Arc<Recording> {
    Arc::default()
}
