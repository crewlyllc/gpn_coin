// Row 433: the vendored Noise config offers /noise/pq-hybrid ahead of the
// classical /noise, and the hybrid upgrade completes end to end over the
// upgrade futures (classical XX → ML-KEM-768 exchange → PSK handshake →
// transport), while the classical protocol name keeps the unchanged XX path.

use futures::channel::mpsc;
use futures::prelude::*;
use libp2p_core::upgrade::{InboundConnectionUpgrade, OutboundConnectionUpgrade};
use libp2p_core::UpgradeInfo;
use libp2p_identity as identity;
use libp2p_noise::{Config, PROTO_CLASSICAL, PROTO_PQ_HYBRID};
use std::pin::Pin;
use std::task::{Context, Poll};

/// Minimal bidirectional in-memory stream over two mpsc channels.
struct Duplex {
    incoming: mpsc::Receiver<Vec<u8>>,
    outgoing: mpsc::Sender<Vec<u8>>,
}

impl AsyncRead for Duplex {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<std::io::Result<usize>> {
        loop {
            match self.incoming.poll_next_unpin(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(Ok(0)),
                Poll::Ready(Some(chunk)) => {
                    let n = chunk.len().min(buf.len());
                    buf[..n].copy_from_slice(&chunk[..n]);
                    return Poll::Ready(Ok(n));
                }
            }
        }
    }
}

impl AsyncWrite for Duplex {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.outgoing.poll_ready(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(e)) => {
                Poll::Ready(Err(std::io::Error::new(std::io::ErrorKind::Other, e)))
            }
            Poll::Ready(Ok(())) => {
                let _ = self.outgoing.start_send(buf.to_vec());
                Poll::Ready(Ok(buf.len()))
            }
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match futures::sink::Sink::poll_flush(Pin::new(&mut self.outgoing), cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(())) => Poll::Ready(Ok(())),
            Poll::Ready(Err(e)) => Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                e,
            ))),
        }
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match futures::sink::Sink::poll_close(Pin::new(&mut self.outgoing), cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(())) => Poll::Ready(Ok(())),
            Poll::Ready(Err(e)) => Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                e,
            ))),
        }
    }
}

fn duplex_pair() -> (Duplex, Duplex) {
    let (a_tx, a_rx) = mpsc::channel(256);
    let (b_tx, b_rx) = mpsc::channel(256);
    (
        Duplex {
            incoming: a_rx,
            outgoing: b_tx,
        },
        Duplex {
            incoming: b_rx,
            outgoing: a_tx,
        },
    )
}

async fn exchange(proto: &'static str) -> (identity::PublicKey, identity::PublicKey) {
    let a_keys = identity::Keypair::generate_ed25519();
    let b_keys = identity::Keypair::generate_ed25519();
    let a_cfg = Config::new(&a_keys).unwrap();
    let b_cfg = Config::new(&b_keys).unwrap();
    let (a_io, b_io) = duplex_pair();

    let (out_res, in_res) = futures::join!(
        a_cfg.upgrade_outbound(a_io, proto),
        b_cfg.upgrade_inbound(b_io, proto),
    );
    let (peer_a, mut io_a) = out_res.expect("outbound upgrade");
    let (peer_b, mut io_b) = in_res.expect("inbound upgrade");
    assert_eq!(peer_a, b_keys.public().to_peer_id());
    assert_eq!(peer_b, a_keys.public().to_peer_id());

    // Data flows in both directions over the established session.
    io_a.write_all(b"hello there").await.unwrap();
    io_a.flush().await.unwrap();
    let mut buf = [0u8; 11];
    io_b.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"hello there");

    io_b.write_all(b"pong").await.unwrap();
    io_b.flush().await.unwrap();
    let mut back = [0u8; 4];
    io_a.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"pong");

    (a_keys.public(), b_keys.public())
}

#[test]
fn the_hybrid_protocol_is_offered_before_the_classical_one() {
    let keys = identity::Keypair::generate_ed25519();
    let cfg = Config::new(&keys).unwrap();
    let offered: Vec<_> = cfg.protocol_info().collect();
    assert_eq!(offered, vec![PROTO_PQ_HYBRID, PROTO_CLASSICAL]);
}

#[test]
fn two_new_nodes_complete_the_hybrid_handshake_and_exchange_data() {
    futures::executor::block_on(exchange(PROTO_PQ_HYBRID));
}

#[test]
fn the_classical_protocol_still_works_unchanged() {
    futures::executor::block_on(exchange(PROTO_CLASSICAL));
}
