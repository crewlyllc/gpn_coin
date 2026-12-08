# Second-coin mining (dual mining)

*Verified against: release 0.3.95 — `GET /api/status` and `GET /api/secondary` were polled live on 2026-11-30 05:26Z (the read shapes below are the 0.3.87 fleet dashboard's own output); the write example was last exercised on box 1 on 2026-11-29 in row 320's proof; the pool failover and `miner-unsupported-device` states were measured on box 3 and box 1 on 2026-12-04 (rows 364/365).*

Your node's card can mine something else while it is not doing AI work. **Second-coin mining**
runs a second, entirely separate miner process beside GPN, on the same GPU, at a share of the
card you choose per device. GPN mining and AI jobs always win: while an AI job holds the GPU,
both the GPN miner and the second miner stop, and both resume afterwards.

> **This is your coin, your wallet, your pool.** Coin B is paid straight to the address you
> type, by the pool you choose. It never touches your GPN account, it is never part of GPN
> earnings, and it is not in the airdrop export. GPN does not take a cut of it.

## 1. What it does, and what it deliberately does not

- **One second miner per card**, chosen per device — a two-GPU box can run Ergo on one card and
  Ravencoin on the other, or nothing on either.
- **Only coins whose DAG fits the card are offered.** The rule is
  `0.95 × nominal VRAM ≥ 2.0 GB (GPN) + coin DAG + 2.0 GB (AI headroom)`, so a card is never
  offered a coin that would be killed by the next AI job. On an 8 GB card the measured Ergo DAG
  no longer fits beside the node (lolMiner fails to allocate with 5.91 GiB free), so the panel
  offers `alephium` there and not Ergo.
- **No new miner is written.** The second coin runs lolMiner (or any wrapper that speaks the
  same argv contract) as a supervised child process — see §5.
- **No arbitrary pool URLs.** Pools are a curated list, checked for reachability; a coin whose
  pools do not answer is not offered at all.

| Nominal card | Coins offered |
|---|---|
| 8 GB (e.g. RTX 4060) | `alephium` — the Ergo DAG (>5.9 GB) cannot fit beside GPN |
| 12 GB | `ergo`, `alephium`, `ravencoin` |
| 16 GB and up (e.g. RTX 5070 Ti) | `ergo`, `alephium`, `ravencoin` |

The curated pools (verified live; a pool that does not answer stratum is removed, not
published):

| Coin | Pools, in attempt order |
|---|---|
| `ergo` | `de.ergo.herominers.com:1180`, `pool.woolypooly.com:3100` |
| `alephium` | `pool.woolypooly.com:3106`, `eu.alph.k1pool.com:1220` |
| `ravencoin` | `rvn.2miners.com:6060` |

If a pool refuses the session (or keeps dropping it), the supervisor walks to the **next** pool
in the list for that card and logs `secondary: device N (<coin>) pool <a> refused — failing over
to <b>`; after one full walk it stops cycling rather than flapping forever. Measured on box 3
on 2026-12-04: the first alephium pool accepted the TCP connection and then dropped every
stratum session for 4+ minutes, while the second authorised the worker and mined at 234 Mh/s —
that is precisely the case the walk handles.

## 2. Enable it from the dashboard

```bash
gpn_node --gui                # http://127.0.0.1:8099
```

On the dashboard, the **Second coin** panel lists only the coins that fit your card. Pick coin,
payout address, pool and intensity per card, tick *Enable*, press Save. The supervisor
reconciles every 5 seconds and logs the result:

```text
[secondary] device 0 ergo, intensity 30%, paused=false
[secondary] device 0 paused (ai-job)
[secondary] device 0 resumed
```

A node with nothing configured logs one line at startup and does nothing else:
`[secondary] off — no second coin configured`.

While the second miner runs, the dashboard shows a conditional **Other earnings** panel. It is
deliberately separate from GPN earnings, because those numbers come from different places and
adding them would be a lie about what the node earned.

## 3. The API (what the panel actually calls)

Two methods on the local dashboard, loopback only — the same surface as the rest of `/api`;
there is no remote write path.

```bash
curl -s http://127.0.0.1:8099/api/secondary
```

Live answer from a node with nothing configured, 2026-11-28:

```json
{"ok":true,"secondary":{"available_coins":[],"cards":[],"default_intensity":30,
 "enabled":false,"max_intensity":50,"min_intensity":5,
 "status":{"cards":[],"updated":0},"vram_gb":0.0}}
```

`available_coins` is computed from `vram_gb`, which the dashboard reads from `GET /api/status`'s
`gpu_vram_gb`. If your node reports no VRAM (`"vram_gb":0.0` and an empty coin list on a card you
know is bigger than 8 GB), that is a reporting fault, not a supported-hardware verdict — see §6.

Save a choice:

```bash
curl -s -X POST http://127.0.0.1:8099/api/secondary \
  -H 'content-type: application/json' \
  -d '{"enabled":true,"cards":[{"device":0,"coin":"ergo",
       "address":"9YOURERGOADDRESS...","pool":"de.ergo.herominers.com:1180",
       "intensity_percent":30}]}'
```

`pool` is the **url** from `available_coins[].pools` (e.g. `de.ergo.herominers.com:1180`,
`pool.woolypooly.com:3100`, `rvn.2miners.com:6060`). The display name (`herominers`,
`woolypooly`, `k1pool`) is also accepted and is stored as its url — the supervisor hands `pool`
to the miner verbatim, so only a url can reach the miner (row 328, fixed 2026-11-30; before that
the name was refused by a message that named it as acceptable).

A bad value is refused *here*, by the same validator the supervisor uses, so the API can never
accept what the miner would refuse to run. Measured the same day:

```json
{"error":"`-` is not a base58 character — this is not a ergo address","ok":false}
```

The state lives in `~/.gpn/secondary.json` (override with `$GPN_SECONDARY_FILE`); the supervisor
writes what it is actually doing to `~/.gpn/secondary-status.json`
(`$GPN_SECONDARY_STATUS_FILE`). Both are JSON files on purpose: supervisor, node and providers
are separate processes, and a file is the cheapest channel that cannot disagree with itself.

## 4. Intensity is a duty cycle, not a vendor flag

`intensity_percent` is 5–50, default **30**. It is enforced as a measured on/off duty cycle over
a 60-second window (30 % = 18 s mining, 42 s off) rather than trusted from a miner option,
because the failure mode of dual mining is an AI job arriving at a busy card. Raising it above
50 is refused with the reason, and the AI-job pause is not configurable: a job always wins.

## 5. The miner contract (bring your own miner)

The supervisor starts one child per enabled card with this argv, and nothing else:

```text
<miner> --coin <ergo|alephium|ravencoin> --pool <url> --address <addr> \
        --device <n> --intensity-percent <p> --status-file <path>
```

`scripts/second-miner-lolminer.sh` is the shipped wrapper: it translates that contract into
lolMiner's flags, enforces the duty cycle and the AI-job pause, and reports
`miner-not-installed` (exit 3) when lolMiner is absent instead of failing silently. Any other
wrapper that speaks the same contract works unchanged.

**Platform note.** Both wrappers ship in every artifact since 0.3.87: the Linux
`second-miner-lolminer.sh` and the Windows `second-miner-lolminer.ps1` (same argv, pause through
`NtSuspendProcess`). The Windows wrapper is pure ASCII on purpose — Windows PowerShell 5.1
decodes scripts with the ANSI code page, so one em dash would break its parse (that exact fault
went to CI on 2026-12-04 and is guarded by a byte check in the release pipeline).

lolMiner is installed separately; GPN does not bundle a third-party miner. Confirm the wrapper
sits beside the binary:

```bash
ls "$(dirname "$(command -v gpn_node)")/scripts/second-miner-lolminer.sh"
```

## 6. When it does not start

| Symptom | Cause and fix |
|---|---|
| `miner-not-installed` | lolMiner (or the wrapper) is not where the node looks: beside the binary (`scripts/…`, then `…`), then `PATH`. Install lolMiner and keep the wrapper beside `gpn_node`. |
| `miner-unsupported-device` | the miner started and rejected the card itself (`Unsupported device or driver version`, e.g. lolMiner 1.98a on an RTX 50-series/Blackwell card). This is **not** a pool or network fault and retrying will not fix it: update lolMiner when a build with that architecture ships, or turn the card's second coin off. Measured on box 1, 2026-12-04 (row 364): 0.3.95 names this state instead of cycling `pool-disconnected`. |
| `pool-refused` | the pool refused the stratum session (wrong coin for that port, banned worker, or a dead endpoint). The supervisor fails over to the next curated pool automatically; if every pool in the list refuses, the state stays `pool-refused` and the `detail` names the last error. |
| `miner-launch-failed` | the wrapper exists but the OS refused to start it — the `detail` carries the OS error (e.g. `cannot start powershell.exe: Access is denied. (os error 5)`). On Windows this is usually an antivirus/EDR decision about a process spawned by an unsigned binary: add an exclusion for the node's install directory, or start the node once more (box 1 measured on 0.3.87, 2026-11-30: the denial cleared on a supervisor restart). It is **not** a missing miner, so do not reinstall lolMiner for it. |
| `pool-disconnected` | the miner's own status file says it cannot reach the pool. Check the pool name is one of the curated ones and that outbound TCP to that port works. |
| No coins offered (`"vram_gb":0.0`) | this node's status does not report `gpu_vram_gb` — the fit rule cannot run, so nothing is offered. Fixed on `main` (0.3.85's fleet dashboard omitted the field); use a build that carries the fix. |
| Second miner keeps stopping | that is the AI-job pause or Idle mode. Both log the transition (`paused (ai-job)` / `paused (idle)`); a job always wins. |
| "device N is configured twice" | each card may appear once. Select one second coin per device. |

## Related

- [Provider address and models](provider-address-and-models) — the VRAM and model gating that
  decides when a mining pause happens.
- [GPU mining](../gpu-mining) — the GPN side of the same card.
- [Node dashboard and Idle mode](node-gui-and-idle) — pausing the GPU by hand.
