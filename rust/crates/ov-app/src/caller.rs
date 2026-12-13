//! Which client is asking. Until 13 December 2026 the logs named the model and the key
//! and never the caller, so a storm could not be attributed to a program: it had to be
//! watched live on the machine. The user agent and the peer address the router saw are
//! both recorded, in the traffic log and on the line of every rejected attempt.
//! Nothing is resolved, guessed or inferred: what the client sent is what is kept.

use axum::extract::Request;
use axum::extract::connect_info::ConnectInfo;
use axum::http::HeaderMap;
use axum::middleware::Next;
use axum::response::Response;
use std::net::SocketAddr;

/// Any user agent worth keeping in a log line. Long ones are cut: the log ring, the
/// JSONL row and the rejection line are read by a person, not parsed by a client.
pub const USER_AGENT_MAX: usize = 64;

/// The peer address of a request, when the router could see one.
///
/// `proxy::core_router` fills this from the connection as its outermost layer, before
/// the guard runs, so a handler behind a rejected token still has it. An address that
/// is not there (a router that was not built for connect info) stays `None`: an
/// invented address in a log is worse than a missing one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Peer(pub Option<SocketAddr>);

/// Read the peer address the router inserted and hand it on as [`Peer`].
/// Attach it as the last `.layer`: it must see the request before the guard answers.
pub async fn peer_info(mut req: Request, next: Next) -> Response {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| *addr);
    req.extensions_mut().insert(Peer(peer));
    next.run(req).await
}

/// The caller of one request, as far as the proxy could see it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Caller {
    /// The user agent the client sent, if it sent one.
    pub user_agent: Option<String>,
    /// The connection it came from, if the router could see it.
    pub peer: Option<SocketAddr>,
}

impl Caller {
    pub fn new(headers: &HeaderMap, peer: Peer) -> Self {
        Self {
            user_agent: headers
                .get(axum::http::header::USER_AGENT)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| readable(value, USER_AGENT_MAX)),
            peer: peer.0,
        }
    }

    /// One short line for a log: the program and the connection that asked.
    /// `unknown client` says the request could not be attributed, which is itself
    /// worth knowing when a storm appears.
    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        if let Some(user_agent) = &self.user_agent {
            parts.push(user_agent.clone());
        }
        if let Some(peer) = self.peer {
            parts.push(peer.to_string());
        }
        if parts.is_empty() {
            return "unknown client".to_string();
        }
        parts.join(" @ ")
    }
}

/// Flatten a client-sent string into one readable line, cut at `max`. Control
/// characters become spaces first: a header is data, never a line break in a log.
fn readable(value: &str, max: usize) -> Option<String> {
    let flat: String = value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    if flat.chars().count() <= max {
        return Some(flat);
    }
    // The whole label, ellipsis included, stays within the cut: one fewer char.
    Some(format!(
        "{}…",
        flat.chars().take(max - 1).collect::<String>()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers_with(user_agent: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(axum::http::header::USER_AGENT, user_agent.parse().unwrap());
        headers
    }

    #[test]
    fn the_label_names_the_program_and_the_connection() {
        let caller = Caller::new(
            &headers_with("opencode/2.5.1"),
            Peer(Some("127.0.0.1:54321".parse().unwrap())),
        );
        assert_eq!(caller.label(), "opencode/2.5.1 @ 127.0.0.1:54321");
        assert_eq!(caller.user_agent.as_deref(), Some("opencode/2.5.1"));
    }

    #[test]
    fn a_long_user_agent_is_cut_short() {
        let long = "opencode/".to_string() + &"x".repeat(90);
        let caller = Caller::new(&headers_with(&long), Peer(None));
        assert!(caller.user_agent.as_ref().unwrap().chars().count() <= USER_AGENT_MAX);
        assert_eq!(caller.label(), caller.user_agent.unwrap());
    }

    /// A user agent with a carriage return inside: the router cannot deliver one
    /// (HTTP forbids CR and LF in a header), so the flattening is checked where it
    /// lives. A header is data, never a line break in a log.
    #[test]
    fn control_characters_never_reach_a_log_line() {
        assert_eq!(
            readable("opencode/2.5.1\r\nDELETE /ops/keys", USER_AGENT_MAX),
            Some("opencode/2.5.1 DELETE /ops/keys".to_string())
        );
        assert!(
            !readable("a\tb\u{0}c", USER_AGENT_MAX)
                .unwrap()
                .contains('\n')
        );
    }

    #[test]
    fn a_request_without_a_user_agent_keeps_its_address() {
        let caller = Caller::new(
            &HeaderMap::new(),
            Peer(Some("[::1]:51234".parse().unwrap())),
        );
        assert_eq!(caller.label(), "[::1]:51234");
    }

    #[test]
    fn nothing_identified_is_said_out_loud() {
        assert_eq!(Caller::default().label(), "unknown client");
    }

    #[test]
    fn the_first_user_agent_of_a_list_is_the_one_kept() {
        let mut headers = HeaderMap::new();
        headers.append(
            axum::http::header::USER_AGENT,
            "opencode/2.5.1".parse().unwrap(),
        );
        headers.append(axum::http::header::USER_AGENT, "curl/8.5".parse().unwrap());
        let caller = Caller::new(&headers, Peer(None));
        assert_eq!(caller.user_agent.as_deref(), Some("opencode/2.5.1"));
    }
}
