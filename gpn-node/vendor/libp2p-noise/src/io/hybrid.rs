// Copyright 2019 Parity Technologies (UK) Ltd.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the "Software"),
// to deal in the Software without restriction, including without limitation
// the rights to use, copy, modify, merge, publish, distribute, sublicense,
// and/or sell copies of the Software, and to permit persons to whom the
// Software is furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
// FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
// DEALINGS IN THE SOFTWARE.

//! Post-handshake hybrid X25519 + ML-KEM-768 key agreement (row 433).
//!
//! When both peers negotiate the `/noise/pq-hybrid` multistream protocol the
//! classical Noise XX handshake is followed, over its already-encrypted
//! session, by:
//!
//! 1. one ML-KEM-768 encapsulation (`hello` 1184 B initiator → responder,
//!    `confirm` 1088 B back) via [`gpn_pq_noise`], deriving a 32-byte PSK bound
//!    to the classical handshake hash;
//! 2. a second Noise handshake with pattern
//!    `Noise_XXpsk3_25519_ChaChaPoly_SHA256` keyed by that PSK, which becomes
//!    the transport session. A classical-only attacker who records the traffic
//!    can read neither the PSK (needs the ephemeral ML-KEM decapsulation key)
//!    nor the X25519 ephemerals alone (the PSK is mixed into the handshake
//!    hash and every transport key).
//!
//! Peers that do not offer `/noise/pq-hybrid` keep the classical `/noise`
//! handshake unchanged (the fallback is the multistream protocol choice, so
//! old binaries keep connecting and a mixed fleet never deadlocks).

use super::framed::Codec;
use super::Output;
use crate::protocol::{noise_params_into_builder, SecretKey, PARAMS_XX_PSK3};
use crate::Error;
use asynchronous_codec::Framed;
use futures::prelude::*;
use std::io;

/// Largest message accepted in the post-handshake exchange (hello is 1184 B).
const MAX_HANDSHAKE_MSG: usize = 4096;

async fn write_msg<T: AsyncWrite + Unpin>(io: &mut T, msg: &[u8]) -> Result<(), Error> {
    io.write_all(&(msg.len() as u32).to_be_bytes()).await?;
    io.write_all(msg).await?;
    io.flush().await?;
    Ok(())
}

async fn read_msg<T: AsyncRead + Unpin>(io: &mut T) -> Result<Vec<u8>, Error> {
    let mut len = [0u8; 4];
    io.read_exact(&mut len).await?;
    let n = u32::from_be_bytes(len) as usize;
    if n > MAX_HANDSHAKE_MSG {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("hybrid handshake message of {n} bytes exceeds {MAX_HANDSHAKE_MSG}"),
        )
        .into());
    }
    let mut buf = vec![0u8; n];
    io.read_exact(&mut buf).await?;
    Ok(buf)
}

/// Run `Noise_XXpsk3_25519_ChaChaPoly_SHA256` with the hybrid PSK over `io`
/// and return the resulting transport state. Empty payloads: identities were
/// already authenticated by the classical XX handshake, and the remote static
/// key is asserted equal to the one the classical handshake authenticated.
async fn psk_handshake<T: AsyncRead + AsyncWrite + Unpin>(
    io: &mut T,
    initiator: bool,
    prologue: &[u8],
    secret: &SecretKey,
    psk: &[u8; gpn_pq_noise::PSK_LEN],
    expected_remote_static: &[u8],
) -> Result<snow::TransportState, Error> {
    let builder = noise_params_into_builder(PARAMS_XX_PSK3.clone(), prologue, secret, None)
        .psk(3, psk);
    let mut hs = if initiator {
        builder.build_initiator()?
    } else {
        builder.build_responder()?
    };
    let mut out = vec![0u8; MAX_HANDSHAKE_MSG];

    if initiator {
        let n = hs.write_message(&[], &mut out)?;
        write_msg(io, &out[..n]).await?;

        let msg = read_msg(io).await?;
        if hs.read_message(&msg, &mut out)? != 0 {
            return Err(Error::AuthenticationFailed);
        }

        let n = hs.write_message(&[], &mut out)?;
        write_msg(io, &out[..n]).await?;
    } else {
        let msg = read_msg(io).await?;
        if hs.read_message(&msg, &mut out)? != 0 {
            return Err(Error::AuthenticationFailed);
        }

        let n = hs.write_message(&[], &mut out)?;
        write_msg(io, &out[..n]).await?;

        let msg = read_msg(io).await?;
        if hs.read_message(&msg, &mut out)? != 0 {
            return Err(Error::AuthenticationFailed);
        }
    }

    let remote = hs.get_remote_static().ok_or(Error::AuthenticationFailed)?;
    if remote != expected_remote_static {
        return Err(Error::UnexpectedKey);
    }

    Ok(hs.into_transport_mode()?)
}

fn rekey<T>(out: Output<T>, transport: snow::TransportState) -> Result<Output<T>, Error>
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    let Output {
        io,
        recv_buffer,
        recv_offset,
        send_buffer,
        send_offset,
    } = out;
    let parts = io.into_parts().map_codec(|_| Codec::new(transport));
    Ok(Output {
        io: Framed::from_parts(parts),
        recv_buffer,
        recv_offset,
        send_buffer,
        send_offset,
    })
}

/// Initiator side of the hybrid upgrade, after the classical Noise XX
/// handshake completed (`binding` is its 32-byte handshake hash).
pub(crate) async fn upgrade_initiator<T: AsyncRead + AsyncWrite + Unpin>(
    mut out: Output<T>,
    binding: &[u8; 32],
    prologue: &[u8],
    secret: &SecretKey,
    expected_remote_static: &[u8],
) -> Result<Output<T>, Error> {
    let (ini, hello) = gpn_pq_noise::Initiator::new(binding);
    write_msg(&mut out, &hello).await?;
    let confirm = read_msg(&mut out).await?;
    let psk = ini.finish(&confirm)?;

    let transport =
        psk_handshake(&mut out, true, prologue, secret, &psk, expected_remote_static).await?;

    tracing::info!(target: "gpn_pq_noise", "{}", gpn_pq_noise::negotiated_log_line());
    rekey(out, transport)
}

/// Responder side of the hybrid upgrade.
pub(crate) async fn upgrade_responder<T: AsyncRead + AsyncWrite + Unpin>(
    mut out: Output<T>,
    binding: &[u8; 32],
    prologue: &[u8],
    secret: &SecretKey,
    expected_remote_static: &[u8],
) -> Result<Output<T>, Error> {
    let hello = read_msg(&mut out).await?;
    let (psk, confirm) = gpn_pq_noise::respond(binding, &hello)?;
    write_msg(&mut out, &confirm).await?;

    let transport =
        psk_handshake(&mut out, false, prologue, secret, &psk, expected_remote_static).await?;

    tracing::info!(target: "gpn_pq_noise", "{}", gpn_pq_noise::negotiated_log_line());
    rekey(out, transport)
}
