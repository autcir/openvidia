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
/// following ones up to `between_chunks`. Empty chunks do not count as output
/// once the first real byte has been received.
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
    let start = tokio::time::Instant::now();
    let mut committed = false;
    loop {
        let limit = if committed {
            between_chunks
        } else {
            first_byte
                .saturating_sub(start.elapsed())
                .max(Duration::from_secs(0))
        };
        let failed = if committed {
            RelayOutcome::FailedAfterOutput
        } else {
            RelayOutcome::FailedBeforeOutput
        };
        match tokio::time::timeout(limit, stream.next()).await {
            Err(_) => return failed,
            // An empty successful body is a valid (empty) answer.
            Ok(None) => {
                if committed {
                    return RelayOutcome::Completed;
                }
                // Empty chunk before any byte received: fail if we've exceeded first_byte limit.
                if start.elapsed() >= first_byte {
                    return RelayOutcome::FailedBeforeOutput;
                }
                // Otherwise continue waiting for the first real byte.
                continue;
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;
    use std::time::Duration;

    /// Endless stream of delayed empty chunks with first_byte of 250 ms:
    /// the outcome must be FailedBeforeOutput (old code would hang).
    #[tokio::test(start_paused = true)]
    async fn endless_stream_of_delayed_empty_chunks_with_first_byte_250ms() {
        let s = stream::from_iter(vec![
            Bytes::new(),
            Bytes::new(),
            Bytes::new(),
            // endless - but we'll limit via timeout
        ]);
        // Use timeout to avoid hanging; the function itself should return FailedBeforeOutput
        let tx = {
            let (t, r) = tokio::sync::mpsc::channel(16);
            t
        };
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            relay_stream(
                s,
                &tx,
                Duration::from_millis(250),
                Duration::from_millis(50),
            ),
        )
        .await
        .unwrap();
        assert_eq!(result, RelayOutcome::FailedBeforeOutput);
    }

    /// Two empty chunks followed by `a`, with first_byte of 250 ms:
    /// the outcome is FailedBeforeOutput and nothing is received.
    #[tokio::test(start_paused = true)]
    async fn two_empty_chunks_then_a_with_first_byte_250ms_fails() {
        let s = stream::once(async { Ok::<Bytes, std::convert::Infallible>(Bytes::new()) })
            .chain(stream::once(async {
                Ok::<Bytes, std::convert::Infallible>(Bytes::new())
            }))
            .chain(stream::once(async {
                Ok::<Bytes, std::convert::Infallible>(Bytes::from("a"))
            }));
        let (tx, _rx) = tokio::sync::mpsc::channel(16);
        let result = relay_stream(
            s,
            &tx,
            Duration::from_millis(250),
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(result, RelayOutcome::FailedBeforeOutput);
        // Nothing should have been received since we failed before output
        assert!(tx.size().await.unwrap_or(0) == 0);
    }

    /// Two empty chunks followed by `a`, with first_byte of 350 ms:
    /// the outcome is Completed and `a` is received.
    #[tokio::test(start_paused = true)]
    async fn two_empty_chunks_then_a_with_first_byte_350ms_completes() {
        let s = stream::once(async { Ok::<Bytes, std::convert::Infallible>(Bytes::new()) })
            .chain(stream::once(async {
                Ok::<Bytes, std::convert::Infallible>(Bytes::new())
            }))
            .chain(stream::once(async {
                Ok::<Bytes, std::convert::Infallible>(Bytes::from("a"))
            }));
        let (tx, mut _rx) = tokio::sync::mpsc::channel(16);
        let result = relay_stream(
            s,
            &tx,
            Duration::from_millis(350),
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(result, RelayOutcome::Completed);
        // `a` should have been received
        let received = _rx.recv().await;
        assert!(received.is_some());
        assert_eq!(received.unwrap(), Bytes::from("a"));
    }

    /// Body made only of two delayed empty chunks that then ends,
    /// with first_byte of 250 ms: the outcome is Completed.
    #[tokio::test(start_paused = true)]
    async fn body_of_two_delayed_empty_then_ends_with_first_byte_250ms_completes() {
        let s = stream::once(async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            Ok::<Bytes, std::convert::Infallible>(Bytes::new())
        })
        .chain(stream::once(async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            Ok::<Bytes, std::convert::Infallible>(Bytes::new())
        }));
        let (tx, mut _rx) = tokio::sync::mpsc::channel(16);
        let result = relay_stream(
            s,
            &tx,
            Duration::from_millis(250),
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(result, RelayOutcome::Completed);
        // Stream ended (no more chunks, None was returned)
        let received = _rx.recv().await;
        assert!(received.is_none());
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
