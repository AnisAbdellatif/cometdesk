//! Unit tests for the parts that need no connection: versions, restarts, message pieces, the
//! local clipboard's dedup, unsent updates and login errors.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};

use cometdesk_clip::{Content, Dedup, Hello};
use tokio::sync::oneshot;

use super::LocalClipboard;
use super::supervise::End;
use super::types::{FileRequest, TransferProgress, agent_is_older, restarted};
use super::update::update_unsent;
use super::writer::{WRITE_PIECE, pieces};

fn hello(protocol: u16, version: &str) -> Hello {
    Hello {
        protocol,
        version: version.into(),
        ..Hello::local("0", "t".into())
    }
}

#[test]
fn older_agents_are_updated_newer_ones_are_not() {
    let ours = env!("CARGO_PKG_VERSION");
    assert!(agent_is_older(&hello(cometdesk_clip::PROTOCOL - 1, ours)));
    assert!(!agent_is_older(&hello(
        cometdesk_clip::PROTOCOL + 1,
        "0.0.1"
    )));
    assert!(!agent_is_older(&hello(cometdesk_clip::PROTOCOL, ours)));
    assert!(agent_is_older(&hello(cometdesk_clip::PROTOCOL, "0.0.1")));
    assert!(!agent_is_older(&hello(cometdesk_clip::PROTOCOL, "99.0.0")));
}

#[test]
fn a_lower_uptime_means_a_restart() {
    assert!(restarted(Some(3600), 40));
    assert!(!restarted(Some(3600), 3610));
    assert!(!restarted(Some(100), 98));
    assert!(!restarted(None, 5));
}

#[test]
fn buffers_are_cut_into_relay_sized_messages() {
    let sizes = |n: usize| -> Vec<usize> { pieces(&vec![0; n]).map(<[u8]>::len).collect() };
    assert!(sizes(0).is_empty());
    assert_eq!(sizes(2 * WRITE_PIECE), [WRITE_PIECE, WRITE_PIECE]);
    assert_eq!(sizes(WRITE_PIECE + 1), [WRITE_PIECE, 1]);
    let buf: Vec<u8> = (0..WRITE_PIECE + 7).map(|i| i as u8).collect();
    assert_eq!(pieces(&buf).collect::<Vec<_>>().concat(), buf);
}

#[test]
fn an_unsent_item_is_new_when_copied_again() {
    let mut local = LocalClipboard {
        dedup: Dedup::default(),
        last_count: None,
    };
    let key = Content::Text("a".into()).key();
    assert!(local.dedup.observe_local(key));
    local.forget();
    // Without a change counter the key must stay: it is all that holds the item back.
    assert_eq!(local.dedup.observe_local(key), cfg!(target_os = "macos"));
}

#[test]
fn a_queued_update_is_unsent() {
    let request = |update| FileRequest {
        path: "agent".into(),
        progress: Arc::new(TransferProgress {
            name: "agent".into(),
            total: 1,
            sent: AtomicU64::new(0),
            cancel: AtomicBool::new(false),
        }),
        reply: oneshot::channel().0,
        batch: None,
        update,
    };
    assert!(!update_unsent(&VecDeque::new(), None, true));
    assert!(!update_unsent(
        &VecDeque::from([request(false)]),
        None,
        true
    ));
    assert!(update_unsent(
        &VecDeque::from([request(false), request(true)]),
        None,
        true
    ));
}

#[test]
fn a_refused_login_is_not_a_lost_connection() {
    let refused = cometdesk::Error::LoginRequired("wrong password".into());
    assert!(matches!(End::from(refused), End::LoginRequired(r) if r.contains("wrong password")));
    assert!(matches!(
        End::from(cometdesk::Error::Unauthorized),
        End::Lost(_, false)
    ));
}
