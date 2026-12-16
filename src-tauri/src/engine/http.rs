//! HTTP clients with time limits. reqwest waits forever by default, so a
//! server that accepts the connection and then goes quiet (a hung
//! llama-server, a stalled download, a provider that never answers) would
//! hold its caller, and any lock it has, until Efitra restarts.
//!
//! The limits are on silence, not on total time: a long answer or a big
//! download is fine as long as bytes keep coming.

use std::time::Duration;

use reqwest::Client;

const CONNECT: Duration = Duration::from_secs(10);

/// The local chat server. A non-streamed answer sends nothing until it's
/// done, and a big prompt on a slow CPU can take minutes: generous.
pub const LOCAL_CHAT: Duration = Duration::from_secs(10 * 60);
/// The local embedding server, per batch.
pub const EMBEDDING: Duration = Duration::from_secs(5 * 60);
/// Cloud providers: thinking models can be quiet for a while.
pub const CLOUD: Duration = Duration::from_secs(5 * 60);
/// Model downloads: no byte for this long means the connection is gone.
pub const DOWNLOAD: Duration = Duration::from_secs(60);

/// A client that gives up after `quiet` without a byte.
pub fn client(quiet: Duration) -> Client {
    Client::builder()
        .connect_timeout(CONNECT)
        .read_timeout(quiet)
        .build()
        // Only fails if the TLS backend can't start, which would break
        // every request anyway.
        .unwrap_or_else(|_| Client::new())
}
