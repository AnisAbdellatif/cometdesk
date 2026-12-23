//! Writer task that owns the WebSocket's write half, so a slow write never stops the session
//! loop from reading (with a transfer in each direction both ends would wait forever).
//!
//! `run.rs` feeds it through [`spawn`]'s channel and ends it with [`Writer::finish`].

use std::time::Duration;

use cometdesk::client::WsStream;
use futures_util::SinkExt;
use futures_util::stream::SplitSink;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;

/// The relay drops a connection over a message of more than 8 MiB, and one buffer can hold a
/// whole 16 MiB clipboard item. It forwards a byte stream, so where the cuts fall is free.
pub(super) const WRITE_PIECE: usize = 64 * 1024;
/// How long the last messages of a session get to leave.
const FLUSH: Duration = Duration::from_secs(1);

pub(super) struct Writer(JoinHandle<Result<(), String>>);

impl Drop for Writer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Room for one buffer: the caller keeps the rest in its `Endpoint` and stops reading files.
pub(super) fn spawn(mut sink: SplitSink<WsStream, Message>) -> (mpsc::Sender<Vec<u8>>, Writer) {
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(1);
    let task = tokio::spawn(async move {
        while let Some(buf) = rx.recv().await {
            for piece in pieces(&buf) {
                sink.send(Message::binary(piece.to_vec()))
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok::<(), String>(())
    });
    (tx, Writer(task))
}

pub(super) fn pieces(buf: &[u8]) -> impl Iterator<Item = &[u8]> {
    buf.chunks(WRITE_PIECE)
}

impl Writer {
    /// Why the task ended, once its channel is closed. Call it once.
    pub(super) async fn error(&mut self) -> String {
        match (&mut self.0).await {
            Ok(Err(e)) => e,
            _ => "connection closed".into(),
        }
    }

    /// Sends what is queued and `rest`, unless the connection is stuck.
    pub(super) async fn finish(mut self, tx: mpsc::Sender<Vec<u8>>, rest: Vec<u8>) {
        let flush = async {
            let _ = tx.send(rest).await;
            drop(tx);
            // A finished task was already awaited by `error`, or has nothing left to send.
            if !self.0.is_finished() {
                let _ = (&mut self.0).await;
            }
        };
        let _ = tokio::time::timeout(FLUSH, flush).await;
    }
}
