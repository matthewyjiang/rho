//! How a job record names a session other than the job's own, such as the
//! starter a turn owes the notice of its end, as `#[serde(with)]` modules
//! for a [`SessionAddress`] field and an optional one.
//!
//! A record names one of this daemon's sessions by its bare id, as every
//! record did before machines could be linked, and another machine's by its
//! whole address, `{"machine": …, "session": …}`. So a record that names
//! only this daemon's sessions is the file an older rho wrote and reads, and
//! a record keeps naming the daemon's own sessions after the daemon takes a
//! new id (see `mesh::identity`). An older rho skips, and logs, a record
//! that names another machine's session.
//!
//! Serde hands a field no context, so the store names the daemon, its
//! [`Here`], for the span of each read and write ([`within`]). Outside one,
//! a record's addresses neither read nor write: the error says so.

use std::cell::RefCell;

use rho_protocol::{SessionAddress, SessionId};
use serde::{de, ser, Deserialize, Deserializer, Serialize, Serializer};

use crate::app::mesh::here::Here;

thread_local! {
    /// The daemon whose record this thread reads or writes, while it does.
    static HERE: RefCell<Option<Here>> = const { RefCell::new(None) };
}

/// Runs `io`, a read or write of a record of `here`'s, on this thread.
pub(super) fn within<T>(here: &Here, io: impl FnOnce() -> T) -> T {
    /// Puts back the daemon an enclosing call named, even if `io` panics.
    struct Restore(Option<Here>);
    impl Drop for Restore {
        fn drop(&mut self) {
            HERE.with(|here| *here.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(HERE.with(|current| current.replace(Some(here.clone()))));
    io()
}

const OUTSIDE: &str = "a job record names sessions only as its store reads or writes it";

/// A session as the file holds it.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Recorded {
    /// One of the daemon's own.
    Own(SessionId),
    /// Another machine's.
    Other(SessionAddress),
}

pub(super) fn serialize<S: Serializer>(
    address: &SessionAddress,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let recorded = HERE.with(|here| {
        let here = here.borrow();
        let here = here.as_ref().ok_or_else(|| ser::Error::custom(OUTSIDE))?;
        Ok(if address.machine == *here.id() {
            Recorded::Own(address.session.clone())
        } else {
            Recorded::Other(address.clone())
        })
    })?;
    recorded.serialize(serializer)
}

pub(super) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<SessionAddress, D::Error> {
    let recorded = Recorded::deserialize(deserializer)?;
    HERE.with(|here| {
        let here = here.borrow();
        let here = here.as_ref().ok_or_else(|| de::Error::custom(OUTSIDE))?;
        Ok(match recorded {
            Recorded::Own(session) => here.at(session),
            Recorded::Other(address) => address,
        })
    })
}

/// The same, for an optional field.
pub(super) mod option {
    use rho_protocol::SessionAddress;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(in crate::app::daemon_host::jobs) fn serialize<S: Serializer>(
        address: &Option<SessionAddress>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match address {
            Some(address) => serializer.serialize_some(&Wrap(address)),
            None => serializer.serialize_none(),
        }
    }

    pub(in crate::app::daemon_host::jobs) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<SessionAddress>, D::Error> {
        Ok(Option::<Unwrap>::deserialize(deserializer)?.map(|Unwrap(address)| address))
    }

    struct Wrap<'a>(&'a SessionAddress);

    impl serde::Serialize for Wrap<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            super::serialize(self.0, serializer)
        }
    }

    struct Unwrap(SessionAddress);

    impl<'de> Deserialize<'de> for Unwrap {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            super::deserialize(deserializer).map(Self)
        }
    }
}
