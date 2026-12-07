## 14:01 PT 0.3.100 §7 first box — attestation re-verified on the exact assets release-cut downloads

- **A0 (CI):** HEAD `722e74d8` is docs-only ⇒ `total_count 0` runs (expected, no wait).
- **§7 attestation gate — ticked.** Re-downloaded both assets from `jeremyzguo/gpn_coin` releases by asset id: linux `gpn-linux.tar.gz` 355,484,390 B `sha256:3a2fd6d3…6ca06` (+bundle 9,209 B), windows `gpn-windows.zip` 264,578,291 B `sha256:65655eaa…f3b2da` (+bundle 9,049 B) — all digests match the API. `cosign verify-blob` on both → `Verified OK` (workflow identity regexps per platform).
- **Next run:** `scripts/release-cut.sh --timeout 300` (budget 15 min; run in background and end the run if it does not finish), then `network.json`/`releases.json` ×2, then §7b/§7c.
- No [TRIAGE], nothing needs Jeremy.

