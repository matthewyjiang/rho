use std::{
    ffi::{OsStr, OsString},
    io,
};

use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer};

use crate::{
    pipe::{self, PipeServer},
    Listen,
};

/// The listener's end of a connection.
type LocalAccepted = NamedPipeServer;
/// The connecting end.
pub type LocalConnected = NamedPipeClient;

/// A listening endpoint only this user can reach, gone as it drops.
pub struct LocalListener {
    pipe: PipeServer,
}

impl LocalListener {
    /// Listens on a new endpoint named after `prefix`, and returns it with
    /// the address [`connect_local`] reaches it at.
    pub fn bind_private(prefix: &str) -> io::Result<(Self, OsString)> {
        let name = OsString::from(format!(
            r"\\.\pipe\{prefix}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let pipe = PipeServer::create(&name)?;
        Ok((Self { pipe }, name))
    }
}

impl Listen for LocalListener {
    type Connection = LocalAccepted;

    /// The next connection. Only this user can open the pipe. Cancel safe.
    async fn accept(&mut self) -> io::Result<LocalAccepted> {
        self.pipe.accept().await
    }
}

/// Connects to the endpoint of a [`LocalListener`] at `address`, once it
/// proved to be this user's.
pub async fn connect_local(address: &OsStr) -> io::Result<LocalConnected> {
    pipe::open(address).await?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("nothing listens on {}", address.display()),
        )
    })
}
