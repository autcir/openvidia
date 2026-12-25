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

/// Forward chunks to `tx`. `first_byte` is one single budget from the start of
/// the call to the first non-empty chunk; each following chunk is awaited up to
/// `between_chunks`. Empty chunks never count as output and never restart
/// `first_byte`.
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
            first_byte.saturating_sub(start.elapsed())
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
                    // A stream that is always ready never trips the timeout above.
                    if !committed && start.elapsed() >= first_byte {
                        return RelayOutcome::FailedBeforeOutput;
                    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;
    use std::convert::Infallible;

    const STEP: Duration = Duration::from_millis(100);

    /// Each chunk arrives after `STEP` of paused tokio time.
    fn delayed(chunks: &'static [&'static str]) -> impl Stream<Item = Result<Bytes, Infallible>> {
        stream::iter(chunks).then(|chunk| async move {
            tokio::time::sleep(STEP).await;
            Ok::<Bytes, Infallible>(Bytes::from(*chunk))
        })
    }

    #[tokio::test(start_paused = true)]
    async fn delayed_empty_chunks_do_not_restart_first_byte() {
        let endless = stream::unfold((), |()| async {
            tokio::time::sleep(STEP).await;
            Some((Ok::<Bytes, Infallible>(Bytes::new()), ()))
        });
        let (tx, mut rx) = mpsc::channel(16);
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            relay_stream(endless, &tx, Duration::from_millis(250), STEP),
        )
        .await;
        assert_eq!(result, Ok(RelayOutcome::FailedBeforeOutput));
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn byte_after_the_first_byte_budget_is_not_relayed() {
        let (tx, mut rx) = mpsc::channel(16);
        let chunks = delayed(&["", "", "a"]);
        let result = relay_stream(chunks, &tx, Duration::from_millis(250), STEP * 2).await;
        assert_eq!(result, RelayOutcome::FailedBeforeOutput);
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn byte_inside_the_first_byte_budget_is_relayed() {
        let (tx, mut rx) = mpsc::channel(16);
        let chunks = delayed(&["", "", "a"]);
        let result = relay_stream(chunks, &tx, Duration::from_millis(350), STEP * 2).await;
        assert_eq!(result, RelayOutcome::Completed);
        assert_eq!(rx.try_recv(), Ok(Bytes::from("a")));
    }

    #[tokio::test(start_paused = true)]
    async fn empty_body_that_ends_well_is_completed() {
        let (tx, mut rx) = mpsc::channel(16);
        let chunks = delayed(&["", ""]);
        let result = relay_stream(chunks, &tx, Duration::from_millis(250), STEP * 2).await;
        assert_eq!(result, RelayOutcome::Completed);
        assert!(rx.try_recv().is_err());
    }
}
