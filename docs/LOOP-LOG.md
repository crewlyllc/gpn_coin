## 13:45 PT 0.3.100 §6 COMPLETE — artifact scan + --version green on both published builds

- **A0 (CI):** HEAD `763a1074` is docs-only ⇒ `total_count 0` runs (expected, no wait).
- **§6 scan — ticked.** Re-downloaded both published assets by asset id (`Accept: application/octet-stream`): linux `gpn-linux.tar.gz` 355,484,390 B `sha256:3a2fd6d3…6ca06`, windows `gpn-windows.zip` 264,578,291 B `sha256:65655eaa…f3b2da` — both match the release-asset digests. Code literals found on BOTH platforms: 385 `peers_live`/`peers_sync` in `gpn_node`(1 each, split-immediate form), 386 `channel-jobs.json` in `gpn_scheduler`(1), 387 `nothing recorded to stop` in `gpn_node`(1), 388 `catch-up: adopted the heavier branch from` in `gpn-node`(1 linux / 2 win), 389 `GPN_SEAL_LEASE` in `gpn-node`(1), 390 `--prepare` in `gpn_update`(3).
- **§6 --version — ticked.** linux: `gpn-node 0.3.100`, `gpn_node 0.3.100 (spec 55, febb6a8756a2…)`, `gpn_update 0.3.100`. Windows exes not runnable here; `0.3.100` present in all three, `0.3.99` in none.
- **Next run:** §7 — run the §5 cosign verifier by hand against the asset `release-cut.sh` downloads, then `scripts/release-cut.sh --timeout 300`, then `network.json`/`releases.json` ×2 checks, then §7b/§7c.
- No [TRIAGE], nothing needs Jeremy.

