## 18:08 PT (2027-01-01) AUDIT — clean (0 faults, 0 fixes)

- **Units:** 35 gpn units listed; all 10 enabled services active/running (gpn-fleet, accesspoint, diffusion, explorer, faucet, finetune, fleet-directive, oracle, provider-heartbeat, provider). No enabled-but-dead unit.
- **Ports:** 9944 (gpn-node), 8092 (gpn_scheduler /v1/models → 5 models), 8093 (provider-heartbeat), 8099 (gpn_fleet, HTTP 200), 11434 (ollama) all listening.
- **Chain:** `system_chain` = "GPN Public Testnet", `system_version` = 0.3.120, `system_peers` = 3 authorities; block advanced 571610 → 571638 in ~2 min.
- **journalctl --user -u gpn-fleet -n 300:** 0 lines matching panic/fatal/taskkill/Incompatible pruning. Tail shows normal Idle sync.
- **Updater:** `~/.gpn/update/update-attempts.json` last entry 0.3.120 outcome `confirmed`, attempts 1, reason "".
- **Release loop** (`cron runs --id feff1358…`): last run status `ok` (17:57 PT; 0.3.121 windows build re-run dispatched after upstream GitHub 500 on asset DELETE; Linux run in_progress). No timeouts/errors.
- **Box 1 (SSH):** gpn-node.exe = `C:\gpn\data\update\current\gpn-node.exe`, :9944 `system_version` = 0.3.120.
- **Release record:** 0.3.120 in `docs/releases/INDEX.md` line 8, archive `docs/releases/archive/0.3.120.md`, 2 `COMPLETE 0.3.120` rows in GPN-LIST. `website/releases.json` = 0.3.120 == live gpncoin.ai/releases.json == local node == box 1 node. 0.3.121 in flight (build), not audited as published.
- **Disk:** `/` 439G, 277G used, **140G avail (32%)** — above the 25% cleanup threshold, no deletions performed. `free -h`: 26 GiB available (limit 4 GiB). Load 1.98. GPU 2986/8188 MiB.
- **Hidden space (measured, kept — owner rule):**
  - `~/.cache/huggingface` 53G (models — never delete)
  - `~/.ci-cache` 25G (owner: keep, report growth)
  - `~/.openclaw/workspace/shared` 15G (never delete)
  - `~/ollama` 8.1G (weights — keep)
  - `/tmp` 5.7G (4.0G `gpn-testnet-snapshot-20270101-120016.tar.gz` from today 04:02, 792M `winverify`, 560M `rel120`, 362M `w119` — all <3 d old, left)
  - `~/.openclaw/plugin-runtime-deps` 1.5G; `~/.cache/gpn-release-cut` 597M (re-downloadable, left — disk healthy); `agents/main/sessions` 551M (289 jsonl >30 d = 336 MB — reported, not deleted per rule); `cron/runs` 36M.
  - No `target/debug` or `*/target/*/incremental` present under the worktree; no bin-snapshots dir.
- Nothing left to fix. No [TRIAGE].

---

