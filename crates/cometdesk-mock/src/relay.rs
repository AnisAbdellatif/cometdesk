//! Clipboard relay of the mock device (`bridge/cometdesk_bridge.py`): forwards bytes between one
//! client WebSocket and one agent TCP connection. Entry points: `Relay::start`, `serve`, `status`.
//! Unlike the real one it makes a second client wait instead of replacing the first.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, mpsc};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::Role;

use crate::State;
use crate::http::Request;

pub(crate) const WS_PATH: &str = "/cometdesk-bridge/ws";
pub(crate) const STATUS_PATH: &str = "/cometdesk-bridge/status";

pub(crate) struct Relay {
    pub addr: SocketAddr,
    /// Agents that connected and wait for a client.
    agents: Mutex<mpsc::Receiver<TcpStream>>,
    client: AtomicBool,
}

impl Relay {
    pub async fn start() -> std::io::Result<Relay> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let (tx, rx) = mpsc::channel(1);
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                if tx.send(tcp).await.is_err() {
                    return;
                }
            }
        });
        Ok(Relay {
            addr,
            agents: Mutex::new(rx),
            client: AtomicBool::new(false),
        })
    }

    pub fn status(&self) -> String {
        let client = self.client.load(Ordering::SeqCst);
        format!(r#"{{"version":"mock","client":{{"connected":{client}}}}}"#)
    }
}

pub(crate) async fn serve<S: AsyncRead + AsyncWrite + Unpin>(
    state: Arc<State>,
    mut io: S,
    req: &Request,
) {
    let Some(relay) = &state.relay else { return };
    if crate::ws::handshake(&mut io, req).await.is_err() {
        return;
    }
    let mut ws = WebSocketStream::from_raw_socket(io, Role::Server, None).await;
    let mut agents = relay.agents.lock().await;
    relay.client.store(true, Ordering::SeqCst);
    if let Some(mut agent) = agents.recv().await {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            tokio::select! {
                msg = ws.next() => match msg {
                    Some(Ok(Message::Binary(b))) => {
                        if agent.write_all(&b).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => {}
                },
                n = agent.read(&mut buf) => match n {
                    Ok(n) if n > 0 => {
                        if ws.send(Message::binary(buf[..n].to_vec())).await.is_err() {
                            break;
                        }
                    }
                    _ => break,
                },
            }
        }
    }
    relay.client.store(false, Ordering::SeqCst);
    let _ = ws.close(None).await;
}
