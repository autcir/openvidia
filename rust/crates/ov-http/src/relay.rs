//! Relay of an upstream body to the client with the commit rule: once a byte of
//! output has reached the client, nothing is replayed to another provider.

use std::time::Duration;

use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use tokio::sync::mpsc;

#[derive(Debug, PartialEq, Eq)]
pub enum RelayOutcome {
    /// The stream ended normally.
    Completed,
    /// Failed before any byte reached the client: another provider may be tried.
    FailedBeforeOutput,
    /// Failed after output started: the caller must end the response, never retry.
    FailedAfterOutput,
    /// The client went away.
    ClientGone,
}

/// Forward chunks to `tx`. The first chunk is awaited up to `first_byte`, the
/// following ones up to `between_chunks`. Empty chunks do not count as output.
pub async fn relay_stream<S, E>(
    stream: S,
    tx: &mpsc::Sender<Bytes>,
    first_byte: Duration,
    between_chunks: Duration,
) -> RelayOutcome
where
    S: Stream<Item = Result<Bytes, E>>,
{
    let mut stream = std::pin::pin!(stream);
    let mut committed = false;
    loop {
        let limit = if committed {
            between_chunks
        } else {
            first_byte
        };
        let failed = if committed {
            RelayOutcome::FailedAfterOutput
        } else {
            RelayOutcome::FailedBeforeOutput
        };
        match tokio::time::timeout(limit, stream.next()).await {
            Err(_) => return failed,
            // An empty successful body is a valid (empty) answer.
            Ok(None) => return RelayOutcome::Completed,
            Ok(Some(Err(_))) => return failed,
            Ok(Some(Ok(chunk))) => {
                if chunk.is_empty() {
                    continue;
                }
                if tx.send(chunk).await.is_err() {
                    return RelayOutcome::ClientGone;
                }
                committed = true;
            }
        }
    }
}

/// Relay `primary`; only if it fails before any output, ask for the fallback
/// stream and relay that. A failure after output is final.
pub async fn relay_with_fallback<S1, S2, E1, E2, F, Fut>(
    primary: S1,
    fallback: F,
    tx: &mpsc::Sender<Bytes>,
    first_byte: Duration,
    between_chunks: Duration,
) -> RelayOutcome
where
    S1: Stream<Item = Result<Bytes, E1>>,
    S2: Stream<Item = Result<Bytes, E2>>,
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Option<S2>>,
{
    match relay_stream(primary, tx, first_byte, between_chunks).await {
        RelayOutcome::FailedBeforeOutput => match fallback().await {
            Some(second) => relay_stream(second, tx, first_byte, between_chunks).await,
            None => RelayOutcome::FailedBeforeOutput,
        },
        other => other,
    }
}
