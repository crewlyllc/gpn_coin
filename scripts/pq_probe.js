#!/usr/bin/env node
// scripts/pq_probe.js — row 355(A): is the TLS key agreement post-quantum HYBRID?
//
// The claim in docs/design-post-quantum.md §7/§8 is that a connection to gpncoin.ai
// negotiates X25519MLKEM768 (a hybrid of X25519 and ML-KEM-768), i.e. traffic captured
// today cannot be decrypted later by a quantum computer. That claim is only worth
// anything if it is measured from a client that can actually offer the group, and the
// result is a *negotiated* group rather than a client-side label.
//
// Usage:
//   node scripts/pq_probe.js [host]              # default gpncoin.ai
//   node scripts/pq_probe.js gpncoin.ai --curve X25519   # control: classical only
//
// Requires Node >= 20 with OpenSSL >= 3.5 (this host: Node 24, OpenSSL 3.5.9).
// Prints one JSON object: {host, protocol, cipher, ephemeral}. Exit 0 on a handshake.
'use strict';

const tls = require('tls');

const args = process.argv.slice(2);
const host = args.find((a) => !a.startsWith('--')) || 'gpncoin.ai';
const ci = args.indexOf('--curve');
const curve = ci >= 0 ? args[ci + 1] : undefined;

const opts = { host, port: 443, servername: host };
if (curve) {
  // Only set the group list when a control run is requested; otherwise let OpenSSL
  // offer its default list, which is what a browser-like client would do.
  opts.ecdhCurve = curve;
}

const sock = tls.connect(opts, () => {
  const out = {
    host,
    protocol: sock.getProtocol(),
    cipher: sock.getCipher() && sock.getCipher().name,
    ephemeral: sock.getEphemeralKeyInfo
      ? sock.getEphemeralKeyInfo()
      : 'getEphemeralKeyInfo unavailable (Node too old)',
  };
  console.log(JSON.stringify(out));
  sock.end();
});

sock.on('error', (e) => {
  console.error(`TLS handshake to ${host}:443 failed: ${e.message}`);
  process.exitCode = 1;
});

sock.setTimeout(10000, () => {
  console.error(`TLS handshake to ${host}:443 timed out`);
  sock.destroy();
  process.exitCode = 1;
});
