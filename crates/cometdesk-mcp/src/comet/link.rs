//! `Link`: one encrypted session with `cometdesk-agent` on the target, through the relay on the
//! device. Opened for a single tool call, because the relay serves one client at a time and the
//! desktop app wants it too. The messages are `cometdesk-clip`'s.

use std::collections::VecDeque;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use cometdesk::Session;
use cometdesk::api::bridge::BRIDGE_WS;
use cometdesk::client::WsStream;
use cometdesk_clip::{Endpoint, Error, Event, Hello, Info, Policy, Role, Secret};
use futures_util::{SinkExt, StreamExt};
use tokio::time::{Instant, sleep, timeout, timeout_at};
use tokio_tungstenite::tungstenite::Message;

/// The agent waits up to 10 s before it connects to the relay again.
const READY_TIMEOUT: Duration = Duration::from_secs(13);
/// How long the relay may still count our previous session.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(2);
/// The agent drops a client that is silent for 45 s.
const PING: Duration = Duration::from_secs(15);
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Link {
    ws: WsStream,
    pub ep: Endpoint,
    events: VecDeque<Event>,
    pinged: Instant,
}

impl Link {
    /// `may_copy`: the agent may send what is copied on the target.
    pub async fn open(session: &Session, secret: &Secret, may_copy: bool) -> Result<Link> {
        let deadline = Instant::now() + RELEASE_TIMEOUT;
        loop {
            let status = session.bridge_status().await?.context(
                "the clipboard bridge is not installed on this device; the user can set it up in the desktop app (Target tab)",
            )?;
            if !status.client.connected {
                break;
            }
            ensure!(
                Instant::now() < deadline,
                "the desktop app is using the target's agent; ask the user to disconnect it"
            );
            sleep(Duration::from_millis(200)).await;
        }
        let hello = Hello::local(env!("CARGO_PKG_VERSION"), "cometdesk-mcp".into());
        let mut link = Link {
            ws: session.ws_connect(BRIDGE_WS).await?,
            ep: Endpoint::new(Role::Client, secret, hello)?,
            events: VecDeque::new(),
            pinged: Instant::now(),
        };
        match link.event(READY_TIMEOUT).await? {
            Some(Event::Ready(_)) => {}
            Some(Event::Mismatch(peer)) => bail!(
                "cometdesk-agent {} on the target does not match this version; the user can update it with the desktop app",
                peer.version
            ),
            _ => bail!(
                "the target's agent is not there: the target is off, nobody is logged in, or cometdesk-agent is not running"
            ),
        }
        link.ep.set_policy(Policy {
            agent_may_send: may_copy,
        })?;
        Ok(link)
    }

    pub async fn flush(&mut self) -> Result<()> {
        if self.ep.has_outgoing() {
            let out = self.ep.take_outgoing();
            self.ws.send(Message::binary(out)).await?;
        }
        Ok(())
    }

    /// The next event, or `None` after `limit`. Sends what is queued first.
    pub async fn event(&mut self, limit: Duration) -> Result<Option<Event>> {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(e) = self.events.pop_front() {
                return Ok(Some(e));
            }
            if self.pinged.elapsed() >= PING {
                self.pinged = Instant::now();
                if self.ep.is_ready() {
                    self.ep.ping()?;
                }
            }
            self.flush().await?;
            let msg = match timeout_at(deadline.min(self.pinged + PING), self.ws.next()).await {
                Err(_) if Instant::now() >= deadline => return Ok(None),
                Err(_) => continue,
                Ok(m) => m,
            };
            match msg {
                Some(Ok(Message::Binary(b))) => match self.ep.receive(&b) {
                    Ok(events) => self.events.extend(events),
                    Err(Error::Handshake) => bail!("COMETDESK_PAIRING is not the agent's code"),
                    Err(Error::Version(_)) => bail!(
                        "cometdesk-agent on the target is too old; the user can update it with the desktop app"
                    ),
                    Err(e) => return Err(e.into()),
                },
                None | Some(Ok(Message::Close(_))) if self.ep.is_ready() => {
                    bail!("the connection to the target's agent was lost")
                }
                None | Some(Ok(Message::Close(_))) => bail!(
                    "the target's agent refused the connection: COMETDESK_PAIRING is probably not its pairing code"
                ),
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(e.into()),
            }
        }
    }

    /// The first event within `limit` that `pick` takes; others are dropped.
    pub async fn find<T>(
        &mut self,
        limit: Duration,
        mut pick: impl FnMut(Event) -> Option<T>,
    ) -> Result<Option<T>> {
        let deadline = Instant::now() + limit;
        while let Some(e) = self
            .event(deadline.saturating_duration_since(Instant::now()))
            .await?
        {
            if let Some(t) = pick(e) {
                return Ok(Some(t));
            }
        }
        Ok(None)
    }

    /// Waits for the agent's answer to request `id`.
    pub async fn ack(&mut self, id: u32) -> Result<()> {
        self.find(ANSWER_TIMEOUT, |e| match e {
            Event::Ack { id: i, result } if i == id => Some(result),
            _ => None,
        })
        .await?
        .context("the target's agent did not answer")?
        .map_err(anyhow::Error::msg)
    }

    /// What the agent knows about the target; it reports that right after connecting.
    pub async fn info(&mut self) -> Result<Info> {
        self.find(ANSWER_TIMEOUT, |e| match e {
            Event::Info(i) => Some(i),
            _ => None,
        })
        .await?
        .context("the target's agent did not say anything about the target")
    }

    /// Ends the session and waits for the relay to notice, so that the next one can start.
    pub async fn close(mut self) -> Result<()> {
        self.flush().await?;
        let _ = timeout(Duration::from_secs(1), async {
            let _ = self.ws.close(None).await;
            while let Some(Ok(_)) = self.ws.next().await {}
        })
        .await;
        Ok(())
    }
}
