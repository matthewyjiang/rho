//! Private local endpoints. Only the current user can connect to a fresh
//! address, and the endpoint goes away when the listener drops.

use std::{future::Future, io, net::SocketAddr};

use tokio::net::{TcpListener, TcpStream};

#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
mod security;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use security::{current_user_sid, CurrentUser, OwnerOnly};
#[cfg(unix)]
pub use unix::{connect_local, current_uid, peer_is_owner, LocalConnected, LocalListener};
#[cfg(windows)]
pub use windows::{connect_local, LocalConnected, LocalListener};

/// What an accept loop listens on. `accept` must be cancel safe.
pub trait Listen {
    type Connection;

    /// The next connection.
    fn accept(&mut self) -> impl Future<Output = io::Result<Self::Connection>> + Send;
}

impl Listen for &TcpListener {
    type Connection = (TcpStream, SocketAddr);

    fn accept(&mut self) -> impl Future<Output = io::Result<Self::Connection>> + Send {
        TcpListener::accept(self)
    }
}
