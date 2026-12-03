## 21:20 PT (05:20Z) A0 hit a real failure — portability guard false positive fixed; §4 observation box ticked

- A0: HEAD `a228689d` is docs-only ⇒ `total_count: 0` (expected). Code SHA `0afc0560` CI run
  **47034771711** still `pending` (04:22Z). Not waited on.
- **Found in the in-flight run 47028457830 (`c7180b22`): job `fmt + clippy` FAILED** at step 6
  `portability guard`, exit 1: `gpn-agent/src/update.rs:8294: [unix] std::os::unix::fs::symlink(&stale, root.join("update").join("current")).unwrap();`.
  Cause: `scripts/check-portability.py` looked back a fixed **12 lines** for a `#[cfg(...)]`; the
  line sits in a `#[cfg(unix)] { … }` block 18 lines long, so a correctly guarded line read as
  unguarded. Ours (tooling), not an upstream problem, and it would have failed every SHA in this
  release including the fix-verification run.
- **Fix:** `gate_extent()` measures the gated region — block gates by brace depth to the matching
  `}`, statement gates (`use …;`) still by statement end with the old 12-line cap. Also tightened:
  a unix-only API inside a `#[cfg(windows)]` block is now a finding (it used to pass, and would
  break the Windows build). New `scripts/tests/test-check-portability.py` — 6 checks, all pass,
  including the exact regression (gated block > 12 lines) and the closed-block boundary.
  Evidence: old script on this tree ⇒ `update.rs:8614 [unix] …` exit 1; new script ⇒
  `portability: OK (no unguarded platform-specific code)` exit 0; whole repo clean.
- **§4 box 1 ticked** (`CI is observed, not waited on`) with the run ids and the failing line.
- Windows release build 47036827457 still `queued` (04:39Z, box-1 runner busy with 47028457830);
  linux 47036817836 `success`. The two remaining §5 attestation boxes wait on the Windows artifact.
- Pushed once. Next run: read the new CI run's conclusion, then §5 attestation boxes.

## 21:00 PT (05:00Z) 0.3.92 §5 attestation-ordering box ticked — cosign path confirmed, gate before publish; linux build succeeded

- A0: origin/main HEAD `51846e66` is docs-only ⇒ no CI run expected (`total_count: 0` is correct). Code SHA `0afc0560`'s run 47034771711 still `pending` behind 47028457830 (`in_progress` since 03:32Z); DESKTOP-USBUADL `busy=True`. Not waited on.
- §5 box: **attestation step before publish, failed attestation blocks release** — repo is `visibility=private, private=true` ⇒ cosign mechanism is the live one. `release-windows.yml`: `Check attestation availability` L739 → `Sign release artifact keyless` L759–779 (`cosign sign-blob --bundle`, throws if no bundle) → `Provenance gate` L781 **with no `if:`** (throws on missing bundle / <200 B / `cosign verify-blob` non-zero) → `publish GitHub Release` L809. Sign → verify → publish; the 0.3.61 after-publish ordering is gone. Ticked.
- **Linux build 47036817836: `completed success`.** Windows 47036827457 still `queued` (box-1 runner busy). Next run reads it; the two remaining attestation boxes need that artifact.
- Stopped after one box per rule.
## 20:55 PT (04:55Z) 0.3.92 §4 batch-docs ticked, §5 started — both builds dispatched, run ends here

- §4 box 1 (docs-only SHAs start no build): `e278eb1e`, `9b4fc5fc` ⇒ `total_count: 0`; `0afc0560` ⇒ `1`. Box 2 ticked with this run's single docs commit `fc07dbb4` (+ the `9710dfa1` tick commit).
- §5 boxes 1–2 (Windows evidence over SSH, second miner): box 1 read-only over `scripts/box1.sh` — AV inventory `Bitdefender Antivirus Free Antimalware, Windows Defender` (row 350's two-product shape on real Windows); firewall `rules=2`, both naming `data\update\current\gpn-node.exe` (0.3.91's single-image set — the precise defect row 352 fixes; new set is observed after deploy in §9); `secondary-status.json` ⇒ `{"cards":[]}`, `lolMiner` count 0 ⇒ feature off, not failing.
- §5 boxes 3–5: **dispatched** `release-linux-selfhosted.yml` run **47036817836** (`in_progress`) and `release-windows.yml` run **47036827457** (`queued`, box-1 runner busy with CI 47028457830) — both `head_sha 9710dfa1`. Handles are in the boxes; next run reads conclusions only.
- **Run ended deliberately after dispatch** (no polling). Remaining §5: attestation ordering/existence/verification (repo is `private` ⇒ cosign `gpn-windows.zip.bundle` + `cosign verify-blob`).
- A0 note: CI run 47034771711 for `0afc0560` was still `pending` at 04:52Z (73 min behind 47028457830, itself `in_progress` since 03:32Z). Not waited on.
## 20:45 PT (04:45Z) 0.3.92 §3 — bump/CHANGELOG/lockstep/seed parity verified and ticked (4/4)

**A0:** HEAD `0afc0560` (row 352 code commit). Its `ci.yml` run **47034771711** is `pending` (created 04:22Z) behind the previous code SHA's run 47028457830 (`in_progress` since 03:32Z); the runner table shows `DESKTOP-USBUADL busy=True`, `openclawassist busy=False`. Not a failure and not waited on — handle recorded in §4.

**Box worked:** §3 Bump and record — all four boxes verified against output from this run and ticked.

- `scripts/bump-version.py --check` ⇒ `lockstep: 15 manifest(s) and 14 lockfile entr(ies) agree`, `gpn version: 0.3.92` (exit 0).
- Bump is in the released tree: commit `f919da38` touched 15 manifests + 14 lockfile entries 0.3.91 → 0.3.92; `git show f919da38:gpn-agent/Cargo.toml` ⇒ `version = "0.3.92"`.
- CHANGELOG §`[0.3.92] - 2026-12-02`: 4,062 chars, `_TODO_` count **0** (parsed the section, not the whole file — the file's older sections contain 77).
- `scripts/tests/test-seed-parity.py` ⇒ `seed parity: PASSED (7/7 files match)`, including the live `https://gpncoin.ai/seeds.json`; both seeds `/dns4/gpn-testnet.duckdns.org…` + `/ip4/142.129.54.88…` in every launcher.

**Noted, not ticked:** §4's two CI boxes wait on run 47034771711's conclusion. Docs-only SHAs checked for the paths-ignore box: `e278eb1e` and `9b4fc5fc` both return `total_count: 0` — `paths-ignore` is intact.

**Next:** §4 (tick box 1 and 2, record the pending run), then §5 dispatch of the two platform builds.
## 20:00 PT (04:00Z) 0.3.92 box 6 — row 352: the firewall rule set now follows the bundle, per image path

**A0:** HEAD `e278eb1e` is a docs commit (`docs/**` paths-ignored) so it starts no CI; the code SHA `a052121f` was `pending` with no conclusion at run start, so it was noted and not waited on. While reading the red run on main (`d200c469`, conclusion `failure`) I found two reasons, both ours and both fixed here: (a) **linux** — `gpn_update_cli::apply_mid_copy_failure_leaves_the_old_supervisor_intact` asserted exit **1**, but since rows 345/349 a failed copy exits **13** (`EXIT_SWAP_FAILED`) and restores the files it replaced; reproduced locally, test updated to 13 + "rolled back/restored" in the message, `gpn_update_cli` **31 passed**. (b) **windows** — `gui::tests::serves_over_http_and_stops_cleanly` panicked at the socket reader with `stream did not contain valid UTF-8`; the reader now reads bytes, decodes lossily and appends the byte count when a body is not valid UTF-8, so a short/garbled body fails the assertion that names the request instead of an anonymous decode error (Linux run of the test: 1 passed).

**Box worked:** 352 (last unticked item in §3b). Commit `a052121f`+1, pushed once.

- **Cause (measured, box 1 2026-12-02 13:07):** Windows matches an application rule against **one image path**. `fix-firewall.ps1` wrote a single rule naming `data\update\current\gpn-node.exe` (falling back to `bin\`), while an update executes from `data\update\versions\<v>\`. So the first bundle update left the node covered by nothing but the TCP 30333 port rule, and `gpn_provider_status.exe` / `gpn_llm_provider.exe` / the other provider binaries had never had a rule at all.
- **Fix:** the helper derives the rule set from the bundle on disk — `Get-GpnBins` lists every `gpn-node.exe`/`gpn_node.exe`/`gpn_*.exe`/`gpn-*.exe` in `bin\`, `data\update\current\` and the newest `data\update\versions\<v>\` (`Get-NewestVersionDir`, version parse with mtime fallback) — and writes one inbound `-Profile Any` program rule per image path plus the 30333 port rule. Rules naming an image that no longer exists are pruned (so the list follows the version instead of growing a dead entry per update); a rule naming another live install's image is still left alone (row 214). `gpn_update --apply` calls `update::reassert_firewall_rules(install)` right after `copy_binaries`, before the restart, so the new tree is covered before anything runs from it. `gpn_node --diagnose` has a `firewall` row: PASS `firewall: N rules for version <v>` or WARN naming each uncovered binary. `uninstall.ps1` now removes every `GPN node (*` rule.
- **Evidence:** `--lib` **944 passed, 0 failed, 15 ignored** (7 new `update::row352_tests`), `--bin gpn_node` 52, `--bin gpn_update` 14; `cargo fmt --check` clean; `clippy --release --all-targets` with ci.yml's allow-list `-D warnings` clean. New `scripts/tests/test-firewall-rules.ps1` (pwsh 7.4.6, cmdlets stubbed with a JSON state store) **all checks passed**: fresh install ⇒ 21 program rules (3 per binary) + TCP 30333, all `Profile Any`; rerun idempotent (`already present ... for version 0.3.92`); a new `versions\0.3.93\` gets 7 rules and the 7 naming `0.3.92` are pruned; non-admin ⇒ exit 2 with the exact elevated command and `missing N of M`; foreign rule left naming its own program; legacy `Private` rule widened to `Any`. `test-defender-exclusions.ps1` + `test-autostart-installers.sh` green. Live `--diagnose` against a fake install: partial rules ⇒ `[WARN] firewall  firewall: 1/7 binaries covered by 1 rule(s) for version 0.3.92 — not covered: gpn_diffusion_provider.exe, ...`; complete ⇒ `[PASS] firewall  firewall: 21 rules for version 0.3.92 (all 7 binaries covered)`.
- **Not provable on this host:** the Windows-only rule creation path against a real Windows Firewall (no Windows box in this run) and the `gpn_update --apply` → helper call under a real swap. Both are exercised by the PS behavioural test (stubbed cmdlets) and by the next box-1 deploy; recorded here rather than claimed.
- **Next:** §3b is complete; the next unticked boxes are §3 (bump/CHANGELOG/seed parity), then §5 build dispatch. The red code run `d200c469` needs its own A0 pass next run.

## 19:52 PT (03:52Z) 0.3.92 box 5 of 5 — row 351: an unreadable GPU is a named condition, not a bare `vram: null`

**A0:** HEAD `9b4fc5fc` had **0** workflow runs (`docs/**` paths-ignored); the only check on the SHA was Cloudflare's `Workers Builds: gpn-coin` (success). Not waited on.

**Box worked:** 351 (first unticked item in §3b). Commit `a052121f`, pushed once.

- **Cause (measured, openclawassist 2026-12-02):** kernel module 580.178.04 vs NVML userland 580.196 ⇒ `nvidia-smi` exits non-zero, the probe's `.filter(status.success())` threw the stderr away, `vram_mb` became null and nothing anywhere said why. The dashboard rendered `—`, indistinguishable from "not measured yet", and `gflops` kept serving a cached attestation.
- **Fix:** `gpu::GpuCondition{detail,fix}` + `nvml_condition_from_output()` recognise `API mismatch` (both versions, from the text, the kernel log's `NVRM:` line, or `/proc/driver/nvidia/version`), the terse `Driver/library version mismatch`, driver-not-loaded and no-devices; any other failure is still named from the tool's own first line. `probe_nvidia_smi()` separates "tool absent" (not a fault) from "tool present, cannot read the card"; `detect_vram`/`GPUMonitor` record it, `last_condition()` publishes it. Surfaces: `/status.gpu_condition`, the signed heartbeat (`Heartbeat.gpu_condition` — deliberately **unsigned**, so a pre-0.3.92 AP still verifies), `/providers.gpu_condition`, node-GUI `/api/status`, `nodestatus::gpu_summary` (the sentence goes where `VRAM used/total` would be), the four site tables print it instead of `—`, and `gpn_node --diagnose` has a `gpu` row.
- **Evidence:** `--lib` **937 passed, 0 failed, 15 ignored** (2 new gpu tests), `--bin gpn_provider_status` 72 (1 new), `--bin gpn_scheduler` 123 (1 new), `--bin gpn_node` 52, `nodestatus` 5/5, `provider_heartbeat` 33/33 (new: `signed_message` byte-identical with the field set). `cargo fmt --check` clean; `clippy --release --all-targets` with ci.yml's allow-list `-D warnings` clean. Live: a stub `nvidia-smi` printing the mismatch ⇒ `[WARN] gpu  gpu: unreadable — the loaded kernel module is 580.196.07 and the userland NVML library is a different build` + fix line; real tool ⇒ `[PASS] gpu  8188 MiB via nvidia-smi`.
- **Next:** box 352 (firewall rules per program path) is the last unticked item in §3b; then §3 bump/CHANGELOG and §5 build dispatch.

## 19:32 PT (03:32Z) 0.3.92 box 4 of 5 — row 350: the registered AV products are now named, so a blocked update is not a bare "Access is denied"

**A0:** HEAD `1324f649` (docs commit) had **0** workflow runs — `docs/**` is paths-ignored. Not waited on.

**Box worked:** 350 (first unticked item in §3b; 343-349 already ticked). Commit `c7180b22`, pushed once.

- **Cause (measured, box 2 2026-12-02):** Avast's Behaviour Shield turned a successful 264 MB download
  into `Access is denied. (os error 5)` at extraction; a folder exception for `C:\gpn\*` did **not**
  stop it. The installer only ever asked Defender (`fix-defender.ps1` reads `Get-MpPreference`), so a
  third-party product was invisible: `SecurityCenter2` reported Avast and nothing read it.
- **Fix:** `update::av_products_from_inventory()` reads `root\SecurityCenter2 AntiVirusProduct`
  (`GPN_AV_INVENTORY` is the offline seam); `parse_av_products()` dedupes/drops headers;
  `third_party_av()` splits Defender from the rest. `--diagnose` has an `antivirus` row (PASS on
  Defender-alone, WARN naming every product + the file/process-not-folder-only fix). `fix-defender.ps1`
  prints one inventory line every run, consent or not. `io_context()` appends
  `a third-party AV is registered: <names> — add <install> and gpn_update.exe to its exceptions,
  folder exclusions alone may not apply to Behaviour Shield` to any os error 5, with the install root
  derived from the failing path.
- **Evidence:** `diagnose_cli` 8/8 (2-product SecurityCenter2 fixture renders both names; Defender-alone
  PASS), `--lib update::` 134/134 (4 new), `test-defender-exclusions.ps1` all passed (invariant updated to
  "one inventory line + one outcome line", +3 checks), `cargo fmt --check` clean, `clippy --release
  --all-targets … -D warnings` clean, `install.ps1` PARSE_OK under pwsh 7.4.6. Live: box 1's helper
  inventory block renders `registered antivirus: Bitdefender Antivirus Free Antimalware, Windows
  Defender -- third-party present (Bitdefender Antivirus Free Antimalware): Defender exclusions do not
  cover it`.
- **Box 2:** owner's manual sandbox — hand-over added to §9 of the checklist (3 commands, expected
  output included), not remote-run.
- **Next:** box 351 (GPU driver/NVML mismatch reported as a bare `vram: unknown`).

## 19:1x PT (03:1xZ) 0.3.92 box 3 of 5 — row 349: the updater stops replacing itself, install is all-or-nothing

**A0:** HEAD `f9dcd937` (docs commit) had **0** workflow runs — `docs/**` is paths-ignored. Not waited on.
(`git fetch` needed the explicit `jeremyzguo` URL: the first `~/.git-credentials` line is `crewlyllc`, so a
plain fetch reported `Repository not found`. Fetched with `$(grep -m1 'jeremyzguo:' ~/.git-credentials)`.)

**Box worked:** 349 (first unticked item in §3b; 343-348 already ticked). Commit `21e6354a`.

- **Cause (measured, box 2):** `--apply` overwrote the running `<install>\bin\gpn_update.exe` and got
  `Access is denied (os error 5)`; its advice ("stop the node/supervisor") cannot work because the
  process that must stop is the updater. Result: `bin` half-old, tree new, `current` on a tree `bin`
  does not have.
- **Fix 1:** when running from the directory it is about to write, copy self to
  `%TEMP%\gpn_update-<pid>.exe` and re-exec there (`GPN_UPDATE_SELF_REEXEC` prevents a loop).
- **Fix 2:** `copy_binaries` snapshots every file it will replace and restores all of them on any
  failure (a file that did not exist before is removed). `rolled_back` is measured, so the report says
  "install rolled back" only when true, otherwise "install MIXED" + which names failed.
- **Fix 3:** `current` is put back with the binaries (`activate_version`), seeding `versions/<current>/`
  on a first managed update, so no state points at a tree `bin` does not match.
- **Proven:** 14/14 `gpn_update` tests (3 new), 130 `update::` lib tests, fmt clean; live on Linux with a
  throwaway state/target: injected failure after 3 of 66 copies ⇒ exit 13, three bins restored
  byte-identical (md5 match), `current` back on 0.3.90, no `.tmp`/backup leftovers; re-run ⇒ exit 0,
  `bin` stamps 0.3.91, `current -> versions/0.3.91`. Windows-only re-exec path typechecked for
  `x86_64-pc-windows-msvc`; its runtime proof rides §5's Windows build and §9's box-2 deploy.

No blockers, no triage items.

## 18:4x PT (02:4xZ) 0.3.92 box 2 of 5 — row 348: one update-dir resolver

**A0:** HEAD `ac550940` (docs audit commit) had **0** workflow runs — correct, `docs/**` is paths-ignored.
**Box worked:** 348 (first unticked item in §3b; 343-347 already ticked).

- Landed `update::update_dir_for()` + `update_layout_from_env()`: one resolver for `--state-dir`,
  `GPN_UPDATE_DIR`, the install implied by the exe (incl. `<install>\data\update\current\x.exe`),
  `base_path/update`, `GPN_PREFIX/update`, `$HOME/.gpn/update` — newest installed bundle wins, older
  candidates are named in a note. Supervisor prints it at startup; `gpn_update`/`--confirm` and
  `gpn_provider_status` use it; the installer already passes `GPN_UPDATE_DIR`.
- Cause it fixes, measured before the change: supervisor on `~/.gpn/node/update` (`current -> 0.3.26`,
  mtime 2026-11-06) while `~/.gpn/update` (timer-written) was `0.3.91` (2026-12-02 14:51).
- Tests: 3 new (`cargo test --lib row348_tests` → 3 passed) covering Windows layout, Unix layout and
  text-only Windows paths; affected suites `update::` 130 / `gpn_update` 12 / `gpn_node` 52 /
  `gpn_provider_status` 71, all green; fmt + ci.yml clippy (`-D warnings`) clean.
- Live: `gpn_update --help` now prints `(default /home/jeremyg/.gpn/update)`.
- Commit `d5162133` pushed — a code push, so CI starts; **not waited on** (next run reads its conclusion).

No blockers, no triage items.

## 18:15 PT (02:15Z) AUDIT — fixed 2 (disk 73G→94G free), needs-attention: GPU driver mismatch (already triaged)

**Disk first.** `df -h /` before **73G free / 439G, 83% used (16.6%)** → after **94G free, 78% used (21.4%)**.
Inodes 10% (`df -i`). No cargo/rustc running at any point of the cleanup (`pgrep -x` empty before each rm).

Deleted (each measured first):
- `~/.ci-cache/gpn-agent-target/debug/incremental` — **3.0G** (rebuildable, no build running).
- `~/gpn-loop/gpn-agent/target/debug` — **7.6G** and `~/gpn-loop/gpn-node/target/debug` — **9.2G** (debug trees of the loop worktree; release trees untouched).
- `~/.cache/gpn-release-cut` — **590M**, `~/.cache/gpn-artifact-verify` — absent (re-downloadable).
- `/tmp/ts.tgz` 29M, `/tmp/fleet-dec1.log` 8M, 19 × `/tmp/gpn-ap-token-it-corrupt-*` 228K.

Left alone, deliberately: **`~/.ci-cache` 109G** (hot — 33,929 files modified in the last 3 days; pruning buys nothing and costs a full rebuild), `~/.cache/huggingface` 53G (XTTS-v2 + diffusion models, in use), `~/.gpn` 24G (chain data), `~/ollama` 8.1G, `~/.openclaw/agents/*/sessions` **200 jsonl >30d = 177M** (report only, owner decision), `~/.openclaw/cron/runs` 34M (18 files >30d, report only), `/tmp/gpn-bundle-proof{,2}` 651M each (1.5 h old — under the 12 h duplicate-verification rule).

**Top five consumers now:** `.ci-cache` 109G · `huggingface` 53G · `.gpn` 24G · `~/.openclaw` 17G (workspace/shared 15G) · `ollama` 8.1G.

**Units.** `list-unit-files | enabled` ⇒ 10 enabled services, **all active**: accesspoint, diffusion, explorer, faucet, finetune, fleet-directive, fleet, oracle, provider-heartbeat, provider. No enabled-but-dead unit. `gpn-node.service` disabled (fleet runs the node) — expected.

**Ports.** 9944, 8092, 8093, 8099, 11434 all open. `system_version` **0.3.91**, `system_health` peers 3 isSyncing false, blocks **404239→404241 in 20 s** (10 s/block). `POST :8092/v1/chat/completions` (llama3.2:1b) ⇒ 200 in **0.304 s**, paid via `"payment":"channel"`. `:8094` channel answers 400 to an empty body (listening, `gpn_llm_provide`).

**Logs.** `journalctl --user -u gpn-fleet -n 300` — **0** matches for `panic|Reason:|ERROR`; only peer re-dial and duplicate-bootnode notices. `~/.gpn/update/update-attempts.json` last row: `0.3.91 … outcome confirmed, attempts 1, reason ""`. Release-loop cron `feff1358` last entry `action finished, status ok` (ts 1796263523155).

**Fault seen and self-healed — all gpn units SIGKILLed at 17:45:54.**
`gpn-fleet`, `-accesspoint`, `-provider`, `-provider-heartbeat`, `-diffusion`, `-finetune`, `-oracle`, `-explorer`, `-faucet`, `-fleet` all: `Main process exited, code=killed, status=9/KILL` in the same second; systemd restarted them (`restart counter is at 1`, fleet back 17:46:00, 6 s). Signature = a name sweep killing every `gpn*` process, i.e. the row-346 stop-path incident already recorded in TOOLS.md; the class fix (SupervisorLock + skip the sweep when the recorded tree is down) landed 17:58 today. No OOM (`dmesg`/journal have no `oom-kill`). No lasting damage: peers 3, chat 0.3 s, height advancing.

**CI.** 4 `cancelled` runs 01:05–01:48Z = superseded pushes in the concurrency group, not failures. `47005899903` Windows job is **in_progress since 00:56Z** but genuinely building on box 1 (`cargo` started 17:58, `rustc` 18:09 local) — not stuck, left running. `47016824032` (HEAD `d200c469`) is `pending` behind it; the release loop is mid-cycle (boxes 346/347 landed), so nothing restarted.

**Release record.** 0.3.91 has all three: `docs/releases/INDEX.md` line 8, `docs/releases/archive/0.3.91.md`, 6 rows in `GPN-LIST.md`. Versions agree: site `releases.json` 0.3.91 == running node 0.3.91 == box 1 RPC 0.3.91 (`C:\gpn\data\update\current\gpn-node.exe`, PID 37596).

**Remains / needs-attention.** GPU: `nvidia-smi` ⇒ `Failed to initialize NVML: Driver/library version mismatch`, NVRM 580.178.04 loaded vs 580.196 userspace; the miner is on the CPU backend (incident alarm `gpu_backend_unusable` firing hourly — 192 min at 02:05Z). Already in `docs/NEEDS-TRIAGE.md` (ROW-337-driver); needs a `modprobe`/reboot window, not an unattended action. Also note: deleting `~/gpn-loop/*/target/debug` while the loop is mid-cycle means its next *debug* build pays a full rebuild (release targets untouched).

## 18:04 PT (02:04Z) — 0.3.92 box 5 of 10: row 347 landed (layout from exe path)

**A0 CI.** HEAD `014a825e` (code) run `47014624668` is `pending` — noted, not waited on.

**A — box 347 ticked.** `gpn_update` now derives the install it belongs to from its own
executable path: `<install>\bin\gpn_update.exe` ⇒ state `<install>\data\update`, target
`<install>\bin`, tried **before** any `$HOME`/`$USERPROFILE` guess. Recognition is
conservative (`install_root_for_exe`: a partner binary beside the exe or a sibling
`data/update`/`update` tree), so `target/debug/gpn_update` is never mistaken for an install.
The refusal now prints every path examined and the fully-resolved command
`"<exe>" --apply --state-dir "<install>\data\update" --target-dir "<install>\bin"`.

**Evidence.** `cargo test --release --bin gpn_update` ⇒ 12 passed / 0 failed (new
`the_install_layout_is_derived_from_the_executable_path`,
`the_refusal_names_what_it_looked_at_and_a_working_command`); fmt + clippy
(`--all-targets`, ci.yml allow-list, `-D warnings`) clean. Live on this host: fake install
under `/tmp/row347/win` with `HOME`/`USERPROFILE` pointed elsewhere and cwd `/tmp` —
`--apply` printed `looked at state /tmp/row347/win/data/update, /tmp/row347/win/update; …`
plus the resolved command (exit 1); with a `current` in place the same call reported
`current 0.3.91 current -> /tmp/row347/install/data/update … up to date (0.3.91)` (exit 0).

**Next.** Box 348 (update-state dir has three sources, no reconciliation).

## 17:58 PT (01:58Z) — 0.3.92 box 4 of 10: row 346 landed (one supervisor per data dir)

**A0 CI.** HEAD `3e480b79` is a docs/log commit ⇒ no run (`total_count: 0`, paths-ignore).
The last code push `b2e0538f` has run `47012861804` pending — noted, not waited on; the
previous push's run `47008650113` is `cancelled`, not a failure.

**A — box 346 ticked.** `SupervisorLock` (exclusive `flock`/`LockFileEx` on
`<base>/supervisor.lock`, the same mechanism as `gpu_yield`) is taken in `main()` **before
`build_children`**, and publishes `pid=… started=… version=… exe=…`. A second start exits
**76 already-running**, naming the holder and `gpn_node --stop` — so the failed-apply
fallback that used `Win32_Process.Create` while the old tree lived can no longer open the
DB or bind 8093. `--stop` kills the pid recorded in that file first (`taskkill /T` /
`SIGTERM`), waits up to 15 s for the exit, and skips the name sweep when the recorded tree
is down (sweep kept only for orphans).

Evidence: `cargo test --bin gpn_node` 52 passed / 0 failed / 1 ignored. The new
`a_second_supervisor_cannot_spawn_a_tree_while_the_first_holds_the_datadir` re-execs the
test binary twice: tree 1 holds the lock + binds a port, tree 2 exits 76 without binding,
the lock file names tree 1's pid, and a second bind fails — one listener, one lock holder
(ephemeral port stands in for 8093). `a_stale_lock_record_names_a_pid_but_does_not_block_the_next_start`
passes. Live: temp base whose `supervisor.lock` named a live `sleep` → `[stop] supervisor pid
N … stopped with its tree` / `[stop] done — the recorded tree is down (no name sweep)`; the
sleep was gone. fmt + clippy (`--release --all-targets`, ci.yml allow-list, `-D warnings`)
clean; `cargo test --release --lib exit_report` 13 passed.

**Incident (self-inflicted, repaired).** While proving `--stop` I ran it on this host with a
temp base but *before* adding the early return: the prefix sweep killed 10 production
processes (scheduler :8092, node, providers). systemd user units auto-restarted within ~40 s;
verified `:9944` peers 3 / not syncing, `:8092` chat answered `job_id 6620`, `:8093` status
up. The early return now makes a recorded-tree stop skip the sweep; note added to TOOLS.md.

Box 347 (`--apply` cannot find the install it belongs to) is next.

## 17:35 PT (01:35Z) — 0.3.92 box 3 of 10: row 345 landed (`--apply` names the path and the stage)

**A0 CI.** HEAD `8b1c13c0` is a docs/log commit ⇒ no run (paths-ignore), expected. The previous run's
code push `e275bbbc` has run 47008650113 `pending` — noted, not waited on.

**A — box 345 ticked.** Commit `b2e0538f`. `update::io_context(op, path, err)` renders
`<op> <path>: <os msg> [exists= writable= readonly= mode=] acl=…`; `writable` is measured by creating
and removing a probe file, ACL from `icacls` (Windows) / `getfacl` (Unix); `UpdateError::at()` re-words a
bare `Io`, and every fs call in `extract_bundle`, `flatten_single_root`, `stage_bundle_file`,
`write_pending`, `switch_current`, `write_previous_pointer`, `copy_binaries` now carries it. `install()`
verifies the downloaded archive before staging, so unpack ≠ download. `InstallStage` ⇒ exit codes 10
download, 11 verify, 12 extract, 13 swap, 14 restart; the message ends `[stage: extract]` and
`install.ps1` logs `FAILED: gpn_update --apply (stage: swap) (exit 13)`.

Evidence: `cargo test --release --lib` 925 passed / 0 failed / 15 ignored — the new test prints a real
sample on this host: `create …/locked/x: Permission denied (os error 13) [exists=false writable=false
readonly=true mode=0o500] acl=user::r-x; group::---; other::---`. `cargo test --release --bin gpn_update`
10 passed (stage codes distinct; a denied copy names `bin/gpn_node` and `writable=false`). fmt clean;
clippy `--all-targets --bin gpn_update` with ci.yml's allow-list `-D warnings` clean; `install.ps1`
parses; the seven `test-update-*.ps1` and `test-install-version-guard.ps1` pass (35/35 in the latter).

Box 346 (two supervisors fighting over one data dir) is next.

## 17:05 PT (01:05Z) — 0.3.92 box 2 of 10: row 344 landed (three versions on the dashboard)

**A0 CI.** HEAD `8301463b` was a docs/log commit ⇒ `total_count: 0`, expected (paths-ignore). This
run's push `e275bbbc` is a code change; its run is left to the next run to read (dispatched-not-waited).

**A — row 344 ticked.** Commit `e275bbbc`. `nodestatus::node_version` reads the running node's own
`system_version` over RPC (digit token normalised, `null` when unreachable — never the supervisor's
number standing in for it); `nodestatus::versions_doc` returns
`{supervisor,node,latest,newest,skew,fix}` with `latest` from the updater's cached `update-state.json`.
`/api/status` carries `versions`; the page header prints `supervisor X · node Y · latest Z`, goes amber
on a skew and shows `start data\update\versions\<newest>\gpn_node.exe`. Both status documents
(gpn_node's and nodestatus::status_doc, i.e. the fleet panel) supply it.
Tests green (`cargo test --release --lib`: 923 passed, 0 failed, 15 ignored) — `versions_doc_shows_all_three_and_marks_the_skew`
(equal box ⇒ no skew/no fix; the observed 0.3.85/0.3.88/0.3.90 ⇒ skew + fix naming 0.3.90; node lagging;
node unreachable ⇒ null and no false skew) and `the_dashboard_shows_supervisor_node_and_latest_side_by_side`.
Live proof: a temporary harness served the real GUI against the production node's RPC —
`system_version -> 0.3.91`, `/api/status` → supervisor 0.3.92 / node 0.3.91 / latest 0.3.96,
`skew: true`, fix `start data\update\versions\0.3.96\gpn_node.exe`; page HTML carried
`renderVersions`, `id="verFix"`, `version skew`. fmt + clippy `--all-targets` (ci.yml allow-list) clean;
`cargo test --bin gpn_node --no-run` compiles.

Box 345 (gpn_update bare `Access is denied`) is next.

## 16:45 PT (00:45Z) — 0.3.92 box 1 of 10: row 343 landed (supervisor runs one bundle)

**A0 CI.** HEAD `85874647` is a docs/log commit ⇒ no run, expected (paths-ignore).

**A — row 343 ticked.** Commit `5f297108`: `update::plan_bundle` decides, `cohere_bundle` acts before
the banner/spawn — newer complete bundle ⇒ re-exec into it (one `bundle-switch` line naming both
versions); otherwise every child comes from the supervisor's own directory, never a `bin_dir` naming a
different version; an unresolved skew logs `kind: version-skew` with both versions and the fix command
and keeps running. Three new tests green (update::tests 125 passed overall), fmt + clippy
`--all-targets` with ci.yml's allow-list clean. Live proof on a fake install (bin 0.3.92 +
versions/0.3.99) printed `kind: bundle-switch: supervisor 0.3.92 -> 0.3.99` and the child banner
`bin_dir=…/versions/0.3.99`; older-only case printed the version-skew line and ran from `bin`.
Box 344 (dashboard three versions) is next.

## 16:25 PT (00:25Z) — 0.3.92 cut and bundled: rows 343–352 (10 items), checklist generated

**A0 CI.** HEAD `ce56f5b5` is a docs/log commit ⇒ no run (paths-ignore), expected. Older code SHAs still
gated: `4e4a0286` `pending`, `4e02748b` `in_progress`, `728cbc51` `cancelled` — noted, not waited on.

**B — 0.3.91 closed.** `releases.json` ⇒ `0.3.91 published 2026-12-02T22:47:06Z`; live node
`system_version` ⇒ `"0.3.91"`; `archive/0.3.91.md` 62/62 ticked; five rows already `COMPLETE 0.3.91`.

**C — 0.3.92 bundled.** No `IN-PROGRESS` rows remained; ten `NEW` rows (343–352) all from the box-2
updater day, all bundled: supervisor runs one consistent bundle and re-execs into the newest (343),
dashboard shows supervisor/node/latest (344), `--apply` errors name op+path+per-class exit codes (345),
single-instance lock stops two trees fighting (346), install located from its own exe path (347), one
`update_dir_for` resolver (348), self-replacement via temp copy + all-or-nothing install (349), AV
products listed in diagnose (350), NVML driver/module mismatch as a named condition (351), firewall
rules follow `versions\<v>` after every swap (352). `bump-version.py patch` ⇒ 0.3.92 (15 manifests,
14 lock entries, network.json); CHANGELOG section written; commits `f919da38` (release) and `07e98bcd`
(checklist) pushed to `main`; `docs/releases/0.3.92.md` generated (10 in 3b, 67 boxes).

No blockers, no [TRIAGE] items. Next run starts box 1 of 0.3.92.

**A0 CI.** No run exists for HEAD `8703ddc2` (docs-only, paths-ignore) — expected, not waited on.

**§8 Verify as a stranger (4/4).** `scripts/release-cut.sh --verify-published --version 0.3.91` exit 0:
linux `354213162` B sha256 `d39419c1…26ce50`, windows `264125000` B sha256 `e3fd1960…5e189a`, both
`matches the manifest`, `PASS`. `check-site-version.sh 0.3.91` green: releases.json ×2 (10 s apart),
`/download` literal, `/docs/downloads` stamp.

**§9 Deploy and confirm (4/4).** Box 1 self-updated 15:49–15:51 PT: `downloading 0.3.91` → `current ->
versions/0.3.91 previous: 0.3.90` → `copied 68 binaries` → `CONFIRMED: 0.3.91 is running … after 148 s`.
Running pids 59556/37596 both from `C:\gpn\data\update\current`; `versions` holds `0.3.90,0.3.91`.

**§10 Prove the behaviour (3/3).** Live 0.3.91 on box 1: `miner-backend.json` ⇒
`{"backend":"opencl","cause":"ok","version":"0.3.91"}` (row 337); collapse WARN at 16:06:32
`0.5 Mhash/s, 18.3x below 8.4 peak … GPU: not throttled, 75C, 253 W; other CUDA clients: ChatGPT.exe,
python.exe` (row 340, induced with 24 CPU burners 16:02–16:05, all killed, recovered 8.4 by 16:08:22);
`2/8 peer slot(s) connected now` 15:52–15:59 (row 341); third-party tenant line naming
ChatGPT.exe/python.exe/ollama.exe (row 342). `Reason:`/`gpn-isolated`/`gpn-forked` = 0 over 8000 lines.

**Filed.** `archive/0.3.91.md` + INDEX row; §10b timing committed (7h51m total, slowest 1h45m release-cut
waiting on the Windows runner). Rows 337,338,340,341,342 → COMPLETE 0.3.91 (release `4e02748b`).

**[TRIAGE]** `incident-alarm.py` appended at 00:04Z: openclawassist GPU present but miner on **cpu**
backend 71 min (cause `gpu_backend_failed`, userspace 580.196.07, since 22:53:33Z) — this host's
split-driver problem from row 337's escalation recurred. Recommend A: reload the NVIDIA modules or
reboot in a window (Xorg on :0 holds the card), then restart gpn-node so it re-probes. Needs his
call on the window; chain is degraded, not stopped. Row-RT-337-driver entry updated by the alarm.

## 15:55 PT (23:55Z) — §7b finished + §7c canary proof published, fleet gate open (0.3.91)

**A0 CI.** `728cbc51` website fix → CI run `46993998226` was `pending` at session start; not waited on
(rules). Docs commit `d021ef0c` starts no run (paths-ignore), expected.

**§7b DONE (4/4).**
- GitHub carries the same version: `jeremyzguo` linux-latest/windows-latest hold the 0.3.91 assets;
  `crewlyllc` mirror digests equal `website/releases.json` (`d39419c1…26ce50` linux, `e3fd1960…5e189a`
  windows); `network.json` `latest_version 0.3.91`.
- Surfaces agree: `gpn-node --version` from the published tarball ⇒ `gpn-node 0.3.91`.
- Capability box n/a: no user-facing capability in this bundle (diagnostics only).

**§7c DONE (4/4) — the gate that had the fleet pinned is now open.**
- Sent `POST :8092/v1/chat/completions {"model":"qwen2.5:0.5b","mode":"onchain"}` ⇒ job `6618`; `/jobs`
  showed it `Completed` for loopback provider `5ENqSp5Q65bx…`.
- `canary-report.py --auto --min-job-id 6617` ⇒ `0.3.91 confirmed by the running node (system_version)`;
  `canary-publish.sh --report` ⇒ committed **4e4a0286**, pushed.
- Live `https://gpncoin.ai/canary.json` flipped `0.3.90` → `0.3.91` at 23:46:10Z and held on a second
  poll ≥10 s later.
- Box 1 (non-canary) updated unattended: `GPN-Update` went `update available 0.3.91` instead of `HELD`,
  applied, restarted, `CONFIRMED: 0.3.91 is running … after 148 s` (15:51:48 PT).

**Blocker on this run only:** box 1 `powershell.exe` returned `Access is denied.` (2026-11-25 class)
for two attempts; worked around with direct `cmd`/`wmic` over the same SSH channel — no workflow
dispatched, no waiting.

**Next box:** §8 verify as a stranger would (`scripts/check-release-anonymous.sh` etc.).
## 15:22 PT (23:22Z) — §7b site-version box: found and fixed stale 0.3.90 stamps on gpncoin.ai

**A0 CI.** Session start: reset to `6671f447` (docs commit) — `head_sha` runs `total_count: 0`
(paths-ignore), expected. Gating run `46939156678` finished `success` earlier; 0.3.91 was published
at 22:47Z.

**Box ticked — §7b `gpncoin.ai serves the new version`.** `scripts/check-site-version.sh` was RED:
`/download` fallback literal `0.3.90` and `/docs/downloads` stamp `0.3.90` while `releases.json` served
`0.3.91`. Cause: `bump-version.py` stamps `network.json` and `website/releases.json` but not the
human-readable literals. Fixed in `728cbc51` (three files) with facts measured this run — spec 55
(`state_getRuntimeVersion`), block 403,571 at 23:21Z (`chain_getHeader`), anonymous HEAD on both
assets `HTTP/2 200` with content-length equal to the manifest (linux 354,213,162 B; windows
264,125,000 B). After Cloudflare deploy (~100 s): script **exit 0**, all five checks OK; live
`/docs/run-a-node` reads `release 0.3.91`, block 403,571.

**CI handle:** the website fix `728cbc51` DID start `CI` run `46993998226` (created 23:22:23Z,
`pending` at 15:23 PT). Not waited on — next run reads its conclusion first.

**Next box:** §7b `GitHub carries the same version` (linux-latest/windows-latest on `jeremyzguo/gpn_coin`,
mirror `crewlyllc/gpn_coin`, `network.json latest_version`).

## 15:02 PT (23:02Z) — §7 version-surface boxes ticked (manifest + repo agree, 0.3.91)

**A0 CI.** Reset to `4572ae71` (docs commit) — no CI run for that SHA (paths-ignore), expected.
Previous gating run stayed `success`.

**Boxes ticked — §7 tail (two verification boxes, one measurement act):**
- `network.json` `latest_version` — `network.json:25` ⇒ `0.3.91` on `origin/main` @ `4572ae71`;
  live `releases.json` ⇒ `version 0.3.91`, `published_at 2026-12-02T22:47:06Z`. Agree.
- `releases.json` twice, 10 s apart — both `HTTP/2 200`, `0.3.91`, identical
  `published_at`, byte-identical bodies (`md5 13eba971…356f`). No cache skew.

**Next box:** §7b `gpncoin.ai serves the new version` (poll `releases.json`, `download.html`,
`docs/run-a-node`, `seeds.json`).

## 14:48 PT (22:48Z) — **CI gate cleared (run 46939156678 = success); 0.3.91 CUT AND PUBLISHED**

**A0 CI.** Reset to `0b2ef383` (loop-log/docs commit) — no CI run expected for it (`paths-ignore`).
The gating run `46939156678` (sha `2662cd84`) is now **`completed success`** at `2026-12-02T22:24:03Z`:
secret-scan success, fmt+clippy success, linux `143725671969` success, windows `143724275317`
success after step 8 `Build + test gpn-agent (release)` finished (2h18m on the job — it was
compiling, not hung, exactly as the 13:40/14:00 SSH probes measured).

**Box ticked — §7 `scripts/release-cut.sh --timeout 300`.** With the gate green,
`./scripts/release-cut.sh --version 0.3.91 --timeout 300 --yes` ran to **exit 0**:
- mirror `crewlyllc/gpn_coin` renamed both assets into place — linux-latest `gpn-linux.tar.gz`
  `sha256 d39419c1…` 354,213,162 B; windows-latest `gpn-windows.zip` `e3fd1960…` 264,125,000 B;
  mirror digests re-verified after the rename (`.old-*` kept as previous build).
- manifest signed, committed `4e02748b`, pushed `0b2ef383..4e02748b HEAD -> main`.
- `https://gpncoin.ai/releases.json` serves **0.3.91**; anonymous re-download both assets ⇒
  `206` + sha256 match; stranger check (no token/cookie) passed; `release-lock: released (0.3.91)`.

**Next box:** §7 `network.json` `latest_version` equals the published version — repo `network.json`
already reads `0.3.91` (commit `5e29d23a`); remaining work is proving the served surface.

## 14:00 PT (22:00Z) — **windows CI job 114 min in but demonstrably compiling (new binaries + examples written); cut still gated**

**A0 CI.** Reset to `9ec54924` (docs/log commit) — `GET /actions/runs?head_sha=9ec54924…`
`total_count: 0`, expected under `paths-ignore`. Gating run unchanged: `46939156678`
(sha `2662cd84`) `status=in_progress`, `updated_at 2026-12-02T20:06:26Z`. Jobs: secret-scan,
fmt+clippy, linux (`143725671969`, all 34 steps) **success**; windows job `143724275317`
still step 8 `Build + test gpn-agent (release)` (started 20:46:57Z, 74 min in that step,
114 min on the job).

**Is it stale? No — measured, not assumed.** `box1.sh` at 14:01:41 PT: `cargo` pid 11268 since
13:09:15 PT with rustc pids 75160/37284 at 13:56:14 / 13:56:45 PT still live; target-dir writes
prove forward motion, not a hung link — `gpn_ml_provider.exe` written 13:56:37 PT,
`examples/entry_state_probe.d` 13:58:22 PT, `.fingerprint/gpn-agent-…/output-example-entry_state_probe`
13:59:01 PT. The build has moved past library metadata (last `.rmeta` 13:13:54 PT) into
binaries/examples, i.e. the tail of `--all-targets`. Cancelling would discard ~2 h of compile work
and hand the §7 gate a `completed:cancelled` verdict that `verify_docs_only_gap` refuses.

**Boxes ticked — 0.** First unticked box remains §7 `scripts/release-cut.sh --timeout 300`; its gate
aborts while `2662cd84` is `in_progress:None`. Nothing in §7–§10 can be earned before the cut, and
§0 forbids bundling new work while a release is in flight.

**Handle carried:** re-run `scripts/release-cut.sh --version 0.3.91 --timeout 300` the moment
`GET /actions/runs/46939156678` ⇒ `completed success`; if `failure`, quote the failing step first.

## 13:40 PT (21:40Z) — **windows CI job proved alive (rustc linking), so not cancelled; cut still gated**

**A0 CI.** HEAD after reset = `db004a77` (docs/log commit) — no CI run expected for it
(`paths-ignore`). The gating run is still `46939156678` (sha `2662cd84`): `in_progress`,
`updated_at 20:06:26Z`. Jobs: secret-scan / fmt+clippy / linux **success**, windows job
`143724275317` (`Build + unit tests (windows, self-hosted)`) **94 min** in step 8
`Build + test gpn-agent (release)` (started 20:46:57Z; step 7 gpn-node release build took 39 min).

**Diagnosis of the 90-minute stale-run rule — it is NOT stale, so it was NOT cancelled.**
`scripts/box1.sh "Get-Process rustc,cargo,link"` at 13:41:34 PT returned live compiler processes
started 13:28:18/13:28:44/13:28:54 PT (rustc pid 73732, 30.7 s CPU; two `link` children) — i.e. a
fresh rustc invocation 13 min old, actively linking the agent release build. Cancelling here would
discard ~54 min of completed compile work and, worse, destroy the only run the §7 gate can accept
(`require_green_ci` → `verify_docs_only_gap` walks `f047419f`'s first-parent ancestors and stops at
`2662cd84`; a cancelled verdict is `completed:cancelled`, which the gate refuses). Under the
cancel-to-avoid-waiting rule the intent is to avoid *waiting inside the run*, not to kill healthy
work — so the run stays and this run ends.

**Boxes ticked — 0.** First unticked box is still §7 `scripts/release-cut.sh --timeout 300`; its
gate aborts while `2662cd84` is `in_progress:None`. Nothing in §7–§10 can be earned before the cut
and no new work may be bundled while a release is in flight.

**Handle carried:** re-run `scripts/release-cut.sh --version 0.3.91 --timeout 300` as soon as
`GET /actions/runs/46939156678` ⇒ `completed success`; on `failure`, quote the failing step first.

## 13:20 PT (21:20Z) — **nothing actionable: §7 cut still gated on the same windows CI job**

**A0 CI.** HEAD after reset = `c9af1de5` (list/docs commit) ⇒ `GET /actions/runs?head_sha=c9af1de5…`
`total_count: 0` — expected for a docs-only SHA, `paths-ignore` intact. The gating run is still
`46939156678` (sha `2662cd84`): **`in_progress`**, linux job **success** (20:11:10Z), windows job
`Build + unit tests (windows, self-hosted)` now **74 min** into step 8 `Build + test gpn-agent
(release)` (started 20:06:25Z, 9 steps still pending behind it). Inside the 90-minute stale-run
window, and box 1's single slot is the constraint — left alone, not polled.

**Boxes ticked — 0.** The first unticked box is §7 `scripts/release-cut.sh --timeout 300`, and its
own gate refuses while `2662cd84` is not `completed success` (`no CI run for f047419; its nearest
verified ancestor 2662cd8 is 'in_progress:None'` from the 12:31 PT attempt). Nothing else in
§7–§10 can be earned before the cut, and no new work may be bundled while the release is in flight.

**Live surfaces read (read-only, for the next run's baseline):** `https://gpncoin.ai/releases.json`
⇒ `version: 0.3.90`; `canary.json` ⇒ `version 0.3.90, ok:true, job_id 6617`; local `network.json`
⇒ `latest_version 0.3.91`. So the site and canary still have to move, and both move off the cut.

**Handle carried:** re-run `scripts/release-cut.sh --version 0.3.91 --timeout 300` the moment
`GET /actions/runs/46939156678` reports `completed success`; if it reports `failure`, read the
failing step and fix it before cutting.

## 13:05 PT (21:05Z) — **§1/§2 earned on the release tree with a fresh test+clippy pass; cut still gated on the windows CI job**

**A0 CI.** HEAD `37a72eed` (log commit, docs-only) ⇒ `total_count: 0`, expected. Run `46939156678`
(sha `2662cd84`) is still `in_progress`: linux `Build + unit tests` **success** at 20:11:10Z; windows
job `143724275317` started **20:06:25Z** and is 54 min into step 8 `Build + test gpn-agent (release)`
of 16. Box 1's runner is `online busy=true` on it. Actively advancing, not stale ⇒ left running, not
polled. The §7 cut box keeps its handle: re-run `release-cut.sh --version 0.3.91` once that run is
`completed success`.

**Boxes ticked — 9 (§1 ×3, §2 ×6), evidence re-taken this run on the release tree.**
- `cargo test --release --lib` (gpn-agent) ⇒ **918 passed, 0 failed, 15 ignored**.
- Targeted: gpn-node `miner_backend_tests` 7/7, `seal_watch` 11/11, `peer_priority_line_tests` 2/2,
  `gpu_collapse_context --include-ignored` 8/8, gpn-agent `gputenant --include-ignored` 8/8 ⇒ 36/36.
- `cargo fmt --all -- --check` exit 0 both workspaces; clippy with **all 27** `CLIPPY_ALLOWS` flags
  parsed out of `ci.yml` plus `-D warnings` ⇒ `Finished` in 11.42 s (gpn-agent) and 17.83 s (gpn-node
  workspace), no warnings. (First attempt with a hand-shortened flag list gave 25 type_complexity
  errors — my flag set, not the tree.)
- §2 call-site / ancestry checked: `39de5c8b`, `eb8a21da`, `9e194c53`, `44a6772e`, `c2a1eb65` all
  ancestors of HEAD; seed-parity guard's genuine first-run failure is quoted in §1.

**Next run:** read `46939156678`'s conclusion only. `success` ⇒ cut (box §7). `failure` ⇒ failing
job log, quote the line, fix before cutting.

## 12:16 PT (20:16Z) — **0.3.91 both builds published + independently verified; cut refused only by the CI gate (windows CI job still running)**

**A0 CI.** `reset --hard origin/main` ⇒ `4eb518c3` (audit doc, docs-only) ⇒ `total_count: 0` for that sha —
expected. Run `46939156678` (sha `2662cd84`, the release commit's nearest CI ancestor) had been `queued` since
18:22Z; it started 19:39Z and at 20:35Z is `in_progress` with linux `success` (20:11:10Z) and windows on
step 7/8. Not stale (30 min of real work), so left running.

**Boxes ticked — 6 (§5 ×3, §6 ×2, §7 ×1), all windows-side, all with pasted output.**
- §5 windows build: run `46942354773` ⇒ **completed success** (`updated_at 20:06:24Z`), sha `f047419f`;
  assets `gpn-windows.zip` 264,125,000 B + `.bundle` 8,705 B on `windows-latest`.
- §5 attestation (private-repo path): the published bundle verifies the published zip; API digest
  `sha256:e3fd1960…` == local `sha256sum`.
- §5 verifier: `cosign verify-blob --bundle gpn-windows.zip.bundle … --certificate-identity-regexp
  '^https://github\.com/jeremyzguo/gpn_coin/\.github/workflows/release-windows\.yml@.*$'` ⇒ **`Verified OK`**.
  Linux half re-verified the same way on `gpn-linux.tar.gz` (`sha256:d39419c1…`) ⇒ `Verified OK`.
- §6 string scan (windows): `sealing at CPU speed` / `connected now` / `CUDA clients: ` in `gpn-node.exe`;
  the 342b literal `a third-party process is holding the card beside the sealer: ` is in **`gpn_node.exe`**
  (`gpn_node.rs:4244`) — 2 hits there, 0 in `gpn-node.exe`, which is the correct split, not a miss.
- §6 `--version` (windows, artifact bytes): `Get-FileHash` on box 1 ⇒ `C:\gpn\bin\gpn-node.exe` `122497C2…`,
  `gpn_node.exe` `06C97BA4…` — byte-identical to the exes unzipped from the published zip. Ran those bytes:
  `gpn-node.exe 0.3.91`, `gpn_node 0.3.91 (spec 55, f047419f6e21f77d719ba31f29ad957d36bfe7f8)`.
- §7 attestation gate: both assets re-downloaded and cosign-verified by hand **before** any cut.

**Blocked box (not a blocker):** `release-cut.sh --version 0.3.91` aborted at its own CI gate —
`no CI run for f047419; its nearest verified ancestor 2662cd8 is 'in_progress:None' -- refusing to sign an
unverified build`. Correct behaviour: `f047419` is a list commit, so the gate maps to `2662cd84` and that run is
still working. Handle written in the box; next run re-runs the cut when `46939156678` completes. Lock released.

No blockers, no [TRIAGE] items.

## 12:10 PT (20:10Z) AUDIT — clean (2 carry-overs, no new faults)

**Cadence:** 6-hourly audit run. Nothing restarted — both runners `busy` (`DESKTOP-USBUADL`, `openclawassist`), 0.3.91 build in flight; no `~/.gpn/release-in-flight` lock, `docs/releases/0.3.91.md` present (in-progress bundle).

**Ports (all LISTEN):** 9944, 8092, 8093, 8099, 11434.
`ss -ltn` grep each. Chain `system_chain` = "GPN Public Testnet", `system_version` = 0.3.90, `system_health` peers=3 isSyncing=false; blocks advanced #402767 → #402769 in 12 s (`chain_getHeader` twice). Fleet log `journalctl --user -u gpn-fleet -n 300`: 0 lines matching panic/`Reason:`/restart/`Incompatible pruning`/update-fail/taskkill; self-heal divergence verdict `match` at #400900.

**Units:** `systemctl --user list-units 'gpn*' --all` — 33 units; all enabled services active. `gpn-node.service` inactive/dead is expected (fleet supervises the node); `gpn-update.service` inactive (timer-driven).

**Updater:** `~/.gpn/update/update-attempts.json` last entry 0.3.90 `outcome: confirmed`, `reason: ""`. `journalctl --user -u gpn-update` last four runs (07:08, 08:15, 09:33, 11:00) all `Finished`.
**Release loop:** `openclaw cron runs --id feff1358…` last = `status ok`; 0.3.91 mid-flight (windows build running).

**Release records:** 0.3.90 has an INDEX row and `archive/0.3.90.md`; GPN-LIST rows 332/333/336 `COMPLETE`; `website/releases.json` 0.3.90 == running node 0.3.90 == box 1 running 0.3.90. Tree `Cargo.toml` 0.3.91 is the in-flight dev bump, not a published mismatch.

**Disk (free FIRST): 119 G / 439 G = 27 % free** (>25 %, no cleanup required; nothing deleted). Top consumers: `~/.ci-cache` 90 G (keep — owner rule), `~/.cache/huggingface` 53 G (models, keep — owner rule), `workspace/shared` 15 G (keep), `~/ollama` 8.1 G (keep), `plugin-runtime-deps` 1.5 G (keep); `/tmp` only 414 M (`gw.zip` 252 M, `fleet4d.log` 41 M — all recent, no files >7 d, no scratch dirs >3 d). No `*/target/debug` reappeared (one `cargo test --test gpn_update_cli` live, pid 1229494 — target dirs untouched). Sessions: `agents/main/sessions` 444 M, **200 `.jsonl` >30 d = 175.5 M** (report only, not deleted). `cron/runs` 34 M. `state/bin-snapshots` absent.

**Box 1 (SSH):** PowerShell interpreter `Access is denied.` on launch (the 2026-11-25 outage class, exit 4) — proxy healthy (`tailscale-userspace` active, :1055 LISTEN, connect OK), so it is the Windows PS layer, not the tailnet. Fell back to `cmd`/`tasklist`/`dir`: box alive, `gpn-node.exe` pid 67764 running from `C:\gpn\data\update\current` = **0.3.90**, plus all five providers (`gpn_llm_provider`, `gpn_diffusion_provider`, `gpn_ml_provider`, `gpn_finetune_provider`, `gpn_provider_status`). Observation (not a fault): `C:\gpn\bin\gpn-node.exe` reports **0.3.91** (in-flight build's deploy step?) while the running node is 0.3.90 — running process uses `data\update\current`, so box 1 still serves 0.3.90; flagged for the release loop.

**GPU (this host):** `nvidia-smi` ⇒ `Failed to initialize NVML: Driver/library version mismatch` (580.178.04 kernel / 580.196.07 userspace) — row 337, already filed `docs/NEEDS-TRIAGE.md` ROW-337-driver, owner-scheduled. NOT new.

**Verdict: clean.** No new faults, nothing fixed (nothing needed it). Carry-overs: (1) box-1 PS interpreter transient — retry in ~30 min, node unaffected; (2) row-337 GPU driver mismatch awaiting the owner-scheduled root/Xorg restore.

## 11:5x PT (19:5xZ) — **0.3.91 windows build is genuinely running (not queued); linux artifact verified: 0.3.91, spec 55, sha f047419f**

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ `c88598f7` ("list: apply cannot replace itself
…"), docs-only ⇒ `GET /actions/runs?head_sha=c88598f7…` ⇒ `total_count: 0` — expected, no build started.
The one check-run on that sha is Cloudflare's `Workers Builds: gpn-coin` ⇒ `completed success`.

**Box worked — §5 windows build (still in flight, left running).** Run `46942354773` is no longer queued:
its job started **19:39:05Z** after 62 min behind CI `46939156678` (still `queued`, sha `2662cd84`),
and is 17 min in with step 11 `build node` `in_progress`, steps 12–24 pending. 79 min from creation,
17 min of real work — under the 90-minute stale-run rule, healthy; conclusion read next run, nothing waited on.

**§6 advanced without ticking — linux half measured.** `gpn-linux.tar.gz` (asset 823613972) downloaded
through the asset API: `sha256:d39419c1f4070bb317323118c87582c41babe80f18f8feb60ddceade2e26ce50` = the
API digest. Extracted: `gpn-node 0.3.91`; `gpn_node 0.3.91 (spec 55, f047419f6e21f77d719ba31f29ad957d36bfe7f8)`
— same sha as both dispatches. Code literals from the bundle: `sealing at CPU speed` (337),
`third-party process is holding the card beside the sealer` (342b), `connected now` (341),
`CUDA clients: ` (340) all FOUND. Windows half of §6/§5-attestation stays open until the zip exists.

**Scanner lesson recorded in the checklist:** rustc splits `format!` literals around their args, so
whole-sentence greps falsely report MISSING on a correct binary; search a literal fragment instead.

No blockers, no [TRIAGE] items.

## 11:4x PT (19:4xZ) — **0.3.91 §0e closed out honestly (2/3, box 1 blocked-venue — item 256); windows build still queued behind box 1's CI job**

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ `a558bee1` ("list: gpn_update cannot locate a
Windows install …"), docs-only ⇒ `GET /actions/runs?head_sha=a558bee1…` ⇒ `total_count: 0` — expected
(no build started). The one check-run on that sha is Cloudflare's `Workers Builds: gpn-coin` ⇒
`completed success` (19:34Z).

**Boxes ticked — §0e (2 of 3).**
- *Stranger lifecycle on a clean Windows guest* — **blocked — venue**, not passed. Venue re-measured
  this run: `scripts/box4.sh` ⇒ `box4: unreachable … SOCKSv5 error: General SOCKS server failure`
  (exit 3, box 4 still powered off); `scripts/box3.sh 'Get-Process gpn_node,gpn-node'` ⇒ **two live
  pids** (10788/13212) — a running node, not wipeable. Box 1 is build-priority (`busy=True`). Item
  **256** (AWAITING-OWNER, 12th carry) holds the question; not re-escalated, per the standing note
  that the loop will not spend further runs on it.
- *Every step failure names a cause a stranger can act on* — `/usr/bin/python3
  scripts/tests/test-lifecycle-fail-actions.py` ⇒ `PASS: 16 Fail call site(s) all name a cause and an
  action to take` (exit 0); also green in CI (`46935527255` step 23, 18:45:01Z).
- *If the lifecycle cannot be run, say so and do not tick it* — ticked: it is stated, and box 1
  carries `blocked — venue` instead of a false pass.

**Still open — §5 windows build.** `release-windows.yml` run `46942354773` is `queued` at 19:4xZ
(66 min); box 1's runner is executing CI `46935527255`'s windows job (`Build + unit tests (windows,
self-hosted)` `in_progress` since 18:15:41Z, `Build + test gpn-agent` step since 18:56Z). Single-slot
contention, under the 90-minute rule — left queued, nothing waited on.

No blockers, no new [TRIAGE] items.
## 11:2x PT (19:2xZ) — **0.3.91 §5 progressed: linux build success ticked, second-miner Windows proof done; windows build still queued (contention)**

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ `4b494639` ("docs(0.3.91): attestation-ordering
box ticked …"), docs-only ⇒ `GET /actions/runs?head_sha=4b494639…` ⇒ `total_count: 0` — expected, no
build started, nothing waited on.

**Boxes ticked — §5.**
- *The second miner actually starts on a Windows box* (row 321): PASS on box 1 (production 0.3.90),
  enabled from the dashboard API (`ok:true`, `vram_gb 15.92`), `secondary-status.json` ⇒
  `state: mining, pid 43440`, detail `19:17:44Z starting ergo via C:\gpn\lolminer\1.98a\lolMiner.exe
  (algo AUTOLYKOS2, device 0, intensity 30%)`; miner live (pid 60716) and its log shows
  `Mining: Autolykos V2 (Ergo)` / `Connected to: de.ergo.herominers.com:1180`. Speed 0.00 Mh/s —
  the known co-located python workload (row 340). Box left clean (`enabled:false`, lolMiner count 0).
- *`release-linux-selfhosted.yml` run 46942318026*: `completed success` at 18:58:56Z, head `f047419f`.

**Still open.** `release-windows.yml` run `46942354773` is `queued` at 19:20Z (42 min); box 1's runner is
`busy` with CI `46935527255` (`77e4a2cb`). Single-slot contention, not a fault — under the 90-minute
rule it stays queued; next run reads its conclusion.

No blockers, no [TRIAGE] items.

## 10:4x PT (18:4xZ) — **0.3.91 §4 closed out; both release builds dispatched at `f047419f` and the run ended (no waiting)**

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ `f047419f` ("list: 343 …"), one file changed
(`GPN-LIST.md | 2 +-`) ⇒ docs-only, so `GET /actions/runs?head_sha=f047419f…` returns `total_count: 0`,
the expected answer. The last code push (`2662cd84`, §3 seed-parity fix) has run `46939156678`, read
once at 18:36Z ⇒ `pending` (created 18:22:11Z, ~14 min queued). Logged, not waited on.

**Boxes ticked — §4 (4/4).**
- *Docs-only must not start a build*: `paths-ignore` (ci.yml:28-36) intact, `f047419f` ⇒ 0 runs, while
  the code push `2662cd84` did get a run — narrow, not broken.
- *Batch docs edits*: this run's §4/§5 edits are one `docs(0.3.91)` commit.
- *CI observed, not waited on*: `46939156678` noted and left queued; both dispatches below followed the
  same discipline.
- *The run that matters is the one for this SHA*: full 40-char sha queried; docs SHA none, expected.

**§5 — dispatched, handles recorded, run ended.**
- `release-linux-selfhosted.yml` run **46942318026** @ 18:37:20Z, head `f047419f`, `queued`.
- `release-windows.yml` run **46942354773** @ 18:37:32Z, head `f047419f`, `queued`.
- Same-SHA box ticked: both report `head_sha f047419f…`, = `git rev-parse HEAD`.
- Both runners were `busy` at dispatch (CI `46939156678` on the linux runner, box 1's single slot) —
  contention, not a fault. Nothing was waited inside this run.

**Next run:** read `46942318026` and `46942354773` conclusions only. `failure` ⇒ failing job log, quote
the line, classify, fix, re-dispatch. `success` ⇒ §5 artifact checks (attestation present for the
published digest, cosign verify), then §6 scan/`--version`, then §7 cut.

No blockers, no [TRIAGE] items.

## 10:2x PT (18:2xZ) — **0.3.91 §3 seed parity: a test that did not exist, and the drift it caught (Windows boot launcher had half the seeds)**

**A0 CI.** `git fetch && git reset --hard origin/main` ⇒ `27f92c5f` (docs-only tip, the 10:0x log).
Check-runs for that sha ⇒ 1 row, `Workers Builds: gpn-coin completed success`; a docs SHA starts no
`ci.yml` run (paths-ignore intact, expected). No failure to read.

**Box worked — §3 "Seed lists still agree across network.json / installers / launchers / release workflow".**
The box pointed at "the parity test" and **no such test existed in the repo** — which is exactly how the
drift below survived unnoticed.
- Wrote `scripts/tests/test-seed-parity.py` (stdlib only): extracts every `/dns4|ip4/.../tcp/N/(ws/)p2p/<id>`
  from `install.sh`, `install.ps1`, `scripts/run-windows.cmd`, `scripts/gpn-autostart.sh`,
  `run-windows-provider.ps1`, `.github/workflows/release-windows.yml`, `worker/worker.js`, normalises
  `/ws/p2p/`≡`/p2p/`, skips truncated ids in prose, compares to `network.json`'s bootnodes +
  `bootstrap_seeds`, and (when reachable) to the live `https://gpncoin.ai/seeds.json`. Offline is a SKIP,
  never a pass.
- **Failing first:** exit 1, `FAIL .github/workflows/release-windows.yml: 1 seed(s)` / `missing:
  /ip4/142.129.54.88/tcp/30333/p2p/12D3KooWAFtUNxc…hSVFo` — six other launchers carried both seeds.
- **Cause:** `release-windows.yml:415`'s inline cmd launcher — the one written to box 1 and started at
  boot — has set `GPN_BOOTNODES` to the `/dns4` seed **only** since 0.3.69 (`git log -L 415,415` ⇒
  `c8090a4d`). If duckdns were down that node could not peer at all, and the `/ip4` copy exists for
  exactly that. Fixed to `/dns4…,/ip4…` (identical to `scripts/run-windows.cmd`).
- **Green after:** `seed parity: PASSED (7/7 files match)`, including live `seeds.json` (2 multiaddrs,
  genesis `0xb8e4636a…9a5c` == `network.json`); `getent hosts gpn-testnet.duckdns.org` ⇒ `142.129.54.88`,
  i.e. the two seeds are one peer by two routes. Guards on the edited workflow: `check-workflow-ascii.sh`
  OK, `check-workflow-run-size.py` 20,535/21,000 escaped chars, `yaml.safe_load` OK.
- Wired the test into `ci.yml`'s lint job (after the portability guard) so this class cannot silently
  return. This is a code change (two workflows) — it must land before §5 builds the Windows artifact.

**Pushed** `2662cd84` (code: two workflows + the new test; docs: checklist + this log) — one push.
GitHub created **CI run `46939156678` at 18:22:11Z, `queued`** for that sha (the box was already
`in_progress` on `46935527255`/`77e4a2cb` since 18:04:40Z). Not waited on; the run id is written into
the checklist's §4 so the next run reads its conclusion. Worth noting: the run record appeared ~3.5 min
after the push, so two earlier `head_sha` queries returned `total_count: 0` — a missing run for a fresh
push is *lag*, not evidence that the push did not trigger.

**Next box:** §4 push verification (docs-only / one-batch / CI observed). **Blocker:** none. **Triage:** none.

## 10:0x PT (18:0xZ) — **0.3.91 box 5/5: row 342 ticked** — a 19 GB commit storm survived on box 1, and the CUDA tenant holding the card is now named

**A0 CI.** reset to `420de275` (docs tip) ⇒ `actions/runs?head_sha=420de275…` ⇒ 0 rows, paths-ignore intact. Run `46921557973` (`5e29d23a`) windows job `in_progress` from 16:50Z; noted, not waited on.

**Box worked — §3b row 342 (ComfyUI + on-device model share the sealer's card; 2026-12-01 paging killed two children).**
- **(a) storm survived on box 1.** `scripts/storm342.ps1` (new, uploaded; scheduled via schtasks because an SSH session kills Start-Process children) committed **19,200 MiB in 13.7 s**, every page touched, held 120 s: free physical **13.3 GB → 263 MB**, released at 134.8 s. In 09:58:48→10:01:30 PT: 11 × `[status] children=6` with every pid unchanged, best #402277→#402286, 7 sealer beats at 8.6–8.8 Mhash/s, 6 `GPU sealed block`, 14 imports, **0** error/panic/fatal/WEDGED/watchdog lines. Pagefile *usage* held ~3.1 GB (Windows trimmed idle ComfyUI) — stated, not glossed.
- **(b) holder named in code.** New `gpn-agent/src/gputenant.rs` + `spawn_gpu_tenant_watch` in `gpn_node.rs`: 60 s `nvidia-smi --query-compute-apps` probe, our own + child pids dropped, one log line per newly-seen client, one line when the card clears, `status_doc.gpu_other_clients` published (`measured:false` when the driver cannot be asked). Box 1's verbatim WDDM rows (`ChatGPT.exe`, `python.exe`, `gpn-node.exe`, all `[N/A]` VRAM, total 16303 MiB) are a test fixture. `cargo test --lib gputenant -- --include-ignored` ⇒ **8 passed**; fmt clean; clippy with ci.yml's allow-list `-D warnings` ⇒ Finished.
- Live printed line from a shipped binary is §10 with 0.3.91 (this host's split driver answers exit 18 — the probe then reports `measured:false` by design).

**Pushed** `44a6772e` (code) + `77e4a2cb` (checklist + list evidence), one push. CI run `46935527255` created for `77e4a2cb` (the push carried code); queued run `46932339113` for `eb8a21da` was cancelled by GitHub's concurrency group — superseded, not a failure.

**Next box:** §3 seed-list parity, then §4 push verification/§5 build. **Blocker:** none. **Triage:** none (the ComfyUI-vs-mining choice is the owner's, non-blocking; the node now names who to stop).

## 09:2x PT (17:2xZ) — **0.3.91 box 4/5: row 341 ticked** — the re-dial line's slot count is the live connected set, pinned by two tests

**A0 CI.** `git reset --hard origin/main` ⇒ `eb8a21da` ("fix(sealer): … row 340 …", the 0.3.91 code tip). No workflow run exists for that sha yet (`actions/runs?head_sha=eb8a21da…` ⇒ 0 rows); the run on the previous sha `5e29d23a` (`CI`, id 46921557973) is `in_progress`, so per A0 it was noted and not waited on. Last concluded code run `376c966d` = success.

**Box worked — §3b row 341 (dials reported as filled slots).** The code had already landed in `376c966d`; this run re-derived the evidence rather than trusting the row's own claim:
- `peer_priority_dial_line()` (`service.rs:3791`) now renders `dialled {dialled}/{planned} ranked peer(s) — … {connected}/{max_peers} peer slot(s) connected now`.
- The call site (`service.rs:2435`) passes `connected.len()` where `connected` is built from `net.network_state().connected_peers` — the live set, not `plan.dial.len()`.
- `cargo test --release -p gpn-node --bin gpn-node peer_priority_line_tests` ⇒ **2 passed / 0 failed**; `a_pass_that_connected_nothing_says_zero` asserts `0/8 peer slot(s) connected now` + `dialled 3/3 ranked peer(s)` and explicitly forbids `3/8 slot(s) filled` (it fails on the pre-change tree); `connected_peers_are_reported_as_connected` asserts `3/8 … connected now` against 2 dialled / 4 planned.

Live printed-line proof on a running binary is deferred to §10 with 0.3.91's deployment — this host still runs 0.3.90, whose wording is the old `slot(s) filled`.

**Next box:** row 342 (pagefile/VRAM pressure beside the sealer). **Blocker:** none. **Triage:** none.

## 10:5x PT (17:5xZ) — **0.3.91 box 3/5: row 340 ticked** — the three sealer rates are now separated (8.4 = ComfyUI, 22.6 = card alone, 0.3 = host CPU starvation) and a collapse line carries the card's own verdict

**A0 CI.** `git reset --hard origin/main` ⇒ `9e194c53` (docs-only tip) ⇒ runs for that sha `total_count: 0`, paths-ignore intact. Run `46921557973` (`5e29d23a`, the 0.3.91 bump) was `in_progress` at 16:00Z — noted, not waited on; last concluded code sha `376c966d` = success.

**Box worked — §3b row 340 (three rates, no explanation).** Part (a) re-proven from the tree: `cargo test --release -p gpn-node --bin gpn-node -- seal_watch` ⇒ **11 passed / 0 failed**; fmt clean; clippy with ci.yml's exact allow-list `-D warnings` ⇒ Finished.

**Part (b), attribution — the earlier ComfyUI hypothesis is WRONG for the 0.3 collapse, and the split is clean:**
- **8.4–8.8 Mhash/s = ComfyUI on the card.** `C:\AI\ComfyUI_py310\user\comfyui.log`: prompt `03:23:49 → 04:04:01` (`Prompt executed in 00:40:10`). Sealer 8.40 across exactly that span, **22.60** in the four minutes after it, **8.7–8.8** again from 04:33 — 0.8 min after the next `got prompt 04:32:04`.
- **0.3–0.9 = host CPU starvation, not a CUDA tenant.** ComfyUI's log is silent for the whole 04:14–04:27 window; `System` log 04:05–04:35 empty; no CUDA job in the node log; no new compute-apps client. The decay starts 20 s before a **VS Code Inno Setup self-update** — `%TEMP%\Setup Log 2026-12-02 #001.txt` `04:14:44.243 Log opened … 04:15:25.559 Installation process succeeded`; prefetch `CODESETUP-STABLE`/`UNINS000`/`POWERSHELL`/`RUNDLL32` 04:14:46–04:15:25.
- **Reproduced end-to-end on box 1** (production node, 20 logical cores): 20 CPU burners for 150 s ⇒ sealer **8.8 → 0.2 Mhash/s** (`153 windows/25.2 s`) while `nvidia-smi` read **2752/3090 MHz, 72 C, 270/300 W**, throttle `0x4` (SW power cap) and the *same three* pids; killing them ⇒ **8.8 within 35 s**. The measured rate is a CPU-round-trip metric as much as a GPU one.

**Code this run:** a collapse now runs `gpu_collapse_context()` — `--query-gpu=clocks.sm,clocks.max.sm,temperature.gpu,power.draw,clocks_throttle_reasons.active` plus `--query-compute-apps=pid,process_name,used_memory` — and WARNs e.g. `… — GPU: not throttled, clocks 2805/3090 MHz, 66C, 223.19 W; other CUDA clients: 15448 ChatGPT.exe (N/A), 46568 python.exe (N/A)`, own pid marked `this node`. 8 tests green including box 1's verbatim CSV; `nvidia-smi` unavailable ⇒ `None` (this host's split driver answers `Failed to initialize NVML: Driver/library version mismatch`, exit 18), so a line is never invented.

**Residual, in the box rather than hidden:** the 04:14–04:27 tail after the installer exited has no individually-named hog in any log readable on box 1. Class proven, onset named; the next collapse names its own holder. Live printed-line proof rides 0.3.91 deployment (§10).

**Next box:** row 341 (re-dial line counts dials as slots). **Blocker:** none. **Triage:** none.

## 08:4x PT (16:4xZ) — **0.3.91 box 2/5: row 338 ticked** — cadence gate attributes a gap to our own restart, proven on today's real journal + a negative control

**A0 CI.** `git reset --hard origin/main` ⇒ `62c2d7b1` (docs-only tip) ⇒ runs for that sha `total_count: 0`, paths-ignore intact. Run `46921557973` on `5e29d23a` (the 0.3.91 bump) is `pending` — noted, not waited on. Last concluded runs: `46909812911`/`376c966d` in_progress, `46898632905`/`47288973` success.

**Box worked — §3b row 338 (a restart by our own supervisor reads as "nothing explains it").**
- Code is in the tree being released: `a7013296` and its follow-up `39de5c8b` are ancestors of HEAD; `git log -1 -- scripts/check-block-cadence.py` ⇒ `39de5c8b`.
- `check-block-cadence.py --self-test` ⇒ **`self-test: PASSED (16/16 cases)`**, incl. `153 s stop caused by our own restart: pass=True` and `restart outside the gap does not count`.
- **Replay on today's real journal** (`-o short-iso`, 01:48–01:57 PT): 5 lifecycle events parsed (Stopping 01:51:50, Started 01:51:50, `version 0.3.90` 01:51:51, PAUSED 01:52:43 / 01:53:13). Feeding those with the real 131.37 s gap `#400423 -> #400424` ⇒ `pass: True, unexplained: 0`, cause `host restart: stopped 01:51:50 / started 01:51:50; version 0.3.90; sealing PAUSED 01:52:43..01:53:13`.
- **Negative control** (same rows, restart events withheld) ⇒ `pass: False, unexplained: 1` — an ordinary silent gap is still unattributed.
- **Deployed behaviour:** `gpn-cadence-gate.service` ran from this repo twice today (Finished 08:01:27, 08:30:27); `~/.gpn/cadence-gate.state` ⇒ `"checked_at":"2026-12-02T16:30:27Z","exit":0,"violations":0,"must_explain":0`, live mid-tail gaps listed as sub-threshold info only — no false attribution introduced.
- Noted, not a blocker: the gate is an ops script run by the user timer from the repo, not a file in the shipped tarball.

**Next box:** row 340 (sealer rate collapse). **Blocker:** none. **Triage:** none.

## 08:2x PT (16:2xZ) — **0.3.91 box 1/5: row 337 ticked** with an executed alarm proof against this host's real split driver; live-node half deferred to §10

**A0 CI.** `git reset --hard origin/main` ⇒ `d2cbedec` (docs-only tip) ⇒ `total_count: 0`, paths-ignore intact. Run `46921557973` on `5e29d23a` (the 0.3.91 bump) is `pending` — noted, not waited on; last concluded code sha `47288973` = success.

**Box worked — §3b row 337 (GPU present, no working GPU backend).** Re-derived the whole claim rather than trusting the row's notes:
- `cargo test --release -p gpn-node --bin gpn-node miner_backend_tests` ⇒ **7 passed / 0 failed** (NVRM parse, newest userspace lib, no-card vs split-driver vs failed-backend classification, record carries every dashboard/alarm field, repeatable CPU line names the pair).
- `scripts/tests/test-incident-alarm.py` ⇒ **54 checks, 0 failed**; `incident-alarm.py --self-test` ⇒ **3 of 3 alarms raised → PASS**.
- **Live alarm proof, no release binary required.** This host is still on the split driver: `/proc/driver/nvidia/version` ⇒ kernel `580.178.04`, newest installed lib is `libnvidia-glcore.so.580.196.07`. Feeding that as the node's `miner-backend.json` (`GPN_MINER_BACKEND`) with a 25-min-old `gpu_since` produced:
  `ALARM gpu: GPU present but the miner is on the cpu backend for 25.0 min (cause driver_module_mismatch; loaded kernel module 580.178.04 vs userspace driver 580.196.07 (NVRM API mismatch)) — this box is sealing at CPU speed` — exit 1, one `- [ ] ALARM-…` line appended.
- Deferred to §10 (stated in the box, not smuggled): the node writing that record on its own first start, and the dashboard field rendering it — both need the shipped binary.

**Next box:** row 338 (cadence gate restart attribution). **Blocker:** none. **Triage:** none.
## 08:0x PT (16:0xZ) — **0.3.91 opened**: five rows bundled (337, 338, 340, 341, 342), checklist generated, nothing else touched

**A0 CI.** HEAD `862feff3` is docs-only ⇒ `total_count: 0` for that sha (paths-ignore intact). Run `46909812911` (`376c966d`, row 341's code) was still `in_progress` at 15:02Z — noted, not waited on. No red conclusion on main's last code sha (`46898632905` / `47288973` = success).

**Condition B satisfied, so this run was C.** `releases.json` serves `0.3.90` (published `2026-12-02T09:12:58Z`), this host's RPC `system_version` ⇒ `0.3.90`, and `docs/releases/archive/0.3.90.md` exists with rows 332/333 already COMPLETE. Nothing left to file.

**Batch cut — 0.3.91.** Row 342 is now one of five ready fixes, so the batch rule (owner 2026-11-25) is met: five ready, none critical (no connect/AI outage in the set), so they ship as one version and one fleet restart. Actions, in order:
1. marked rows **337, 338, 340, 341, 342** `IN-PROGRESS` in `GPN-LIST.md` with `BUNDLED 0.3.91` notes;
2. `scripts/bump-version.py patch` ⇒ `0.3.91` across **15 manifests + 14 lockfile entries**, `network.json latest_version 0.3.91`;
3. wrote the `## [0.3.91]` CHANGELOG section (Added: miner-backend record + third-party GPU tenant named; Changed: cadence gate restart attribution, re-dial line counts connections, sealer names a throughput collapse; Fixed: unusable GPU no longer looks healthy) — no `_TODO_` left;
4. `/usr/bin/python3 scripts/make-release-checklist.py 0.3.91` ⇒ `docs/releases/0.3.91.md`, `5 in-progress`, one box per row;
5. ticked the three §3 boxes with evidence (`lockstep: 15 manifest(s) and 14 lockfile entr(ies) agree`, `gpn version: 0.3.91`);
6. one commit, one push: **`5e29d23a`**.

**CI for the cut.** `Cargo.toml`/`network.json` are not docs, so the push must build: run **`46921557973`** dispatched (`pending` at 16:02Z). Not waited on — next run reads its conclusion.

**Next run starts at box 1 of `docs/releases/0.3.91.md`** (row 337, miner-backend proof on a host whose GPU driver is genuinely split: kernel `580.178.04` / userspace `580.196.07`).

## 07:4x PT (15:4xZ) — no IN-PROGRESS, batch 4/5; row-336's stall is host-wide (new row 342); row-340 attribution still open with three hypotheses dead

**A0 CI.** HEAD `a69ebd77` is docs-only ⇒ no run for that sha (paths-ignore intact, as expected). Run `46898632905` (`47288973`, row 340's code) is now **completed/success** — the windows self-hosted job that was 74 min in at the last run finished green, so main's last code sha with a conclusion is green. Run `46909812911` (`376c966d`, row 341's code) is `in_progress` at 15:39Z (windows job started 15:27Z, linux queued) — noted, not waited on.

**0.3.90 re-checked (condition B).** `releases.json` ⇒ `0.3.90`, published `2026-12-02T09:12:58Z`; box 1's running process is `C:\gpn\data\update\current\gpn-node.exe` = `gpn-node.exe 0.3.90` (started 02:01 PT, GPU sealing, `Successfully mined block` at 07:39:45); this host's `gpn-node --version` ⇒ `0.3.90`, spec 55. Nothing left to file.

**No bundle cut.** Four ready fixes (337, 338, 340, 341), batch rule needs five; none critical. New row 342 is filed but has no code yet, so it does not count toward the five.

**Row 340 — the 04:14–04:27 PT rate collapse (22.6 → 0.3–0.9 Mhash/s) was measured end-to-end on box 1, and three candidate causes are now dead:** (a) no AI job (zero `[provider]`/`[diffuse]`/`[ml]`/`[finetune]` lines in 04:05–04:35, `assignments.json` last written 2026-11-30 09:47, and the only GPU guard event is a **1-second** park at 04:17:29→04:17:30); (b) the sealer was never parked — every beat says `still searching … N nonce window(s) searched`, so it was starved, not paused; (c) no OS event (`Get-WinEvent` System 04:05–04:35 ⇒ *No events were found*, verified two ways). What the box does carry: two long-lived third-party CUDA clients on the same card — ComfyUI `C:\Python310\python.exe -m main` (parent `C:\AI\ComfyUI_py310`, **28.9 GB** working set since 12-01 10:36) and the ChatGPT/Codex `on_device_model` service. They are a lead, not a finding: no ComfyUI render exists in the last 24 h, and the sealer recovered to 22.6 with both still resident. Evidence appended to row 340.

**Row 336 reframed — the 486 s silence on 2026-12-01 was host-wide, not node-local.** `C:\gpn\node.log:117285` at 19:51:20Z: `[provider] ! [watchdog] provider made NO progress for 308s (phase "reconcile", 151 pass(es) completed, pid 70276, budget 300s) - the loop is wedged; exiting with 75`, then `provider: exited (exit code 75) after 4792s - restarting in 1000ms`, then `[node] 19:51:20 conn: connected peers = 0`. A second independent child stalled inside the same window and both resumed in the same second — so a node-process-only cause cannot be right. The box's `Win32_PageFileUsage` shows `PeakUsage 19257 MB` on 63.8 GB RAM with ComfyUI holding 28.9 GB: a paging storm stalls everything at once. Filed as **row 342** (sealer/liveness must survive a 19 GB pagefile storm, and the node must name a third-party process holding >20% of the card's VRAM). The `spawn_silence_watchdog` fix from row 336 still stands — silence is now reported rather than read as "starting".

**No [TRIAGE] item.** Row 342's code half needs no decision; whether box 1's operator should stop ComfyUI while mining is an operator choice, not a build decision.

## 07:19 PT (15:19Z) — no IN-PROGRESS, batch 4/5 still; nothing to cut; CI windows job long-running

**A0 CI.** HEAD `376c966d` (row 341 code) → run `46909812911`, created 15:02Z, **pending** at 15:19Z — not
waited on. Run `46879954578` (`92ea07c3`, the row-337 fmt/clippy fix) is **completed/success**, so main is
green on the last code SHA that has a conclusion; `3eb40337` was the red run and is superseded. Run
`46898632905` (`47288973`, row 340): fmt+clippy **success**, secret-scan **success**, linux **success**,
windows self-hosted still `in_progress` at 14:05Z start (~74 min) — single-slot build, not a fault.

**0.3.90 re-checked (condition B).** `releases.json` ⇒ `version 0.3.90`, published
`2026-12-02T09:12:58Z`, linux sha256 `b7211a89…`, windows `108a3543…`; node RPC `system_version` ⇒
`0.3.90`; `docs/releases/archive/0.3.90.md` has **0 unticked boxes**; rows 332–336 read `COMPLETE 0.3.90`
and `INDEX.md` carries the 0.3.90 row. Nothing left to file.

**No bundle opened.** Zero `IN-PROGRESS` rows; four fixes are ready and landed but unshipped — 337
(miner-backend record + alarm, `92ea07c3`), 338 (restart attribution in the cadence gate, `a7013296`),
340 (throughput-collapse WARN, `47288973`), 341 (re-dial line reports connections, `376c966d`). Batch rule
needs five; none is CRITICAL (no peering/registration failure, no AI path down — 337/340 are mining-speed
hazards with alarms now in code). Waited deliberately; no manufactured fifth.

 (re-dial line counted attempts, not connections); restart-cost measured

**A0 CI.** HEAD `d7f7defb` is docs-only → no `ci.yml` run for it (paths-ignore intact). The code run in
flight, `46898632905` (head `47288973`, row 340), at 15:05Z: `fmt + clippy` **success**, `secret-scan`
**success**, `Build + unit tests (linux)` **success**, `Build + unit tests (windows, self-hosted)` still
`in_progress` (started 14:05Z on DESKTOP-USBUADL). Not waited on — read it next run.

**Measured row 338's second-order note (restart → first import).** Six restarts in the `gpn-fleet` journal
(4 d, 213,726 lines): 0.3.85 **50 s**, 0.3.86 **26 s**, 0.3.87 **30 s**, 0.3.88 **32 s**, 0.3.88 (reboot)
**26 s**, 0.3.89 **30 s**, 0.3.90 **116 s**. The 0.3.90 start is the only one that went through zero peers:
`conn: connected peers = 0` at 01:52:13, `No peers — block sealing is PAUSED` at **01:52:43** and
**01:53:13**, first peer 01:53:26, first import 01:53:47 — so the 131.37 s gate gap in row 338 is one of
these, and the peerless window is ~85 s longer than a normal restart. Two `No peers` lines exist in four
days, both from that start.

**New row 341 filed and its code landed (unshipped — 4 of 5).** The line an operator reads to answer "did
the re-dial work" answered with attempts: at 01:52:13Z 0.3.90 logged
`peer-priority: dialled 3/3 ranked peer(s) … 3/8 slot(s) filled` while the heartbeat two lines later said
`Idle (0 peers)` for the next 65 s. Cause: the count was `plan.dial.len()` (addresses handed to
`add_known_address`), and nothing in that 73 s window logs a dial failure or timeout — which is why
attributing the gap needed the journal rather than the node's own words. Fix: `peer_priority_dial_line()`
in `gpn-node/node/src/service.rs` now renders `{connected}/{max_peers} peer slot(s) connected now` from the
live peer set, attempts stay labelled `dialled`. Proof: `cargo test --release -p gpn-node --bin gpn-node
peer_priority_line_tests` ⇒ **2 passed / 0 failed** (`a_pass_that_connected_nothing_says_zero` forbids the
exact old string; `connected_peers_are_reported_as_connected` pins the populated case); `cargo fmt --all --
--check` clean; `cargo clippy --release --workspace --all-targets` with ci.yml's `CLIPPY_ALLOWS … -D
warnings` ⇒ `Finished`, no warnings.

**Batch: 4 of 5, no cut.** Ready and unshipped = 337 (GPU-backend alarm), 338 (gate attributes its own
restart), 340 (sealer throughput collapse), 341 (re-dial line). None is critical under the 2026-11-25 rule
(no peering or AI path is down; 341 is the line, not the peering), so no version cut. No row IN-PROGRESS.

**Unchanged, owner-scheduled:** `NEEDS-TRIAGE ROW-337-driver` — the loaded NVIDIA module is still
580.178.04 against userspace 580.196.07, so this host seals on the CPU miner. Nothing touched (the ollama
CUDA context is the only reason AI still serves); the next host restart is the fix.

## 06:4x PT (14:4xZ) — no IN-PROGRESS, batch 3/5; 0.3.90 re-verified complete; cadence gate 06:31 PASS; row 337's hazard observed live on this host; no bundle

**A0 CI.** HEAD `c1499943` is docs-only → **0 runs** for this sha (correct, `paths-ignore docs/**`). The code
commit in flight, `47288973` (row 340 sealer rate-collapse), run **46898632905** is `in_progress` at 14:39Z —
noted, not waited on. Last completed code run **46879954578** on `92ea07c3` ⇒ **success**.

**0.3.90 stands complete and filed.** `https://gpncoin.ai/releases.json` ⇒ `"version": "0.3.90"`,
`published_at 2026-12-02T09:12:58Z`, linux asset `b7211a89…`; running node answers
`system_version` ⇒ `0.3.90` on `127.0.0.1:9944`; `gpn-fleet`/`gpn-accesspoint`/`gpn-provider` all `active`.

**Batch: 3 of 5, no cut.** NEW/unshipped = 337 (GPU-backend alarm for a CPU fallback), 338 (cadence gate
attributes a gap to our own restart), 340 (sealer names a throughput collapse against its own session peak).
None is critical under the 2026-11-25 rule (peering/AI paths unaffected), so the batch waits for two more.
No rows IN-PROGRESS ⇒ nothing to work in §3b. (Row 314 is `DONE` and needed no release: its fix is
`scripts/incident-alarm.py` + tests, verified by the 44/44 suite, not a binary.)

**Cadence gate 06:31 PASS.** Window blocks 401395..401494: mean gap 17.32 s, median 11.99 s, max 88.76 s;
clause 1 ($\le$ 11.50x mean = 199.3 s) **0 violations**; clause 2 5 gaps >3x mean, all below the significance
threshold (memoryless tail); clause 3 observed 1 vs 0.67 expected, P(X$\ge$1) = 0.487. `RESULT: PASS`.

**Row 337 corroborated live on this host — the hazard is real here, the AI path is not affected.**
`/proc/driver/nvidia/version` ⇒ module **580.178.04**, userspace now **580.196.07**; the new client refuses the
old module: `nvidia-smi` ⇒ `Failed to initialize NVML: Driver/library version mismatch`, `NVML library version:
580.196`. This is exactly the split the 00:40Z unattended `dpkg` upgrade created. It does **not** break serving
today because ollama kept its pre-upgrade CUDA context: `POST :8092/v1/chat/completions` ⇒ 200 in **4.33 s**
(`eval time 98.76 ms / 8 tokens`, prompt 130.57 ms / 36 tokens). Consequence recorded, no service surgery done:
a reboot here loads 580.196 and clears the split, while restarting ollama/node now would throw away a working
context for no gain. Next host restart is the fix; row 337's code half (the alarm that makes this visible) rides
the batch.

**Triage cleanup.** `NEEDS-TRIAGE.md` item 194 closed — row 194 was proved and shipped COMPLETE in 0.3.75
(both halves: shallow reorg + `reorg=refused:deep-fork`), so the open question was stale.

## 06:2x PT (14:2xZ) — no IN-PROGRESS, batch still 3/5; HEAD verified fmt+clippy clean under CI's REAL allow-list; cadence gate PASS; no bundle

**A0 CI.** HEAD `740493da` is docs-only → 0 runs (correct: `paths-ignore docs/**`). The one code commit in
flight, `47288973` (row 340 sealer rate-collapse WARN), run **46898632905** is `in_progress` at 14:05Z — noted,
not waited on. Last completed code run **46879954578** on `92ea07c3` ⇒ **success**.

**Lint gate verified locally on HEAD, and the first attempt was a FALSE RED.** Read `CLIPPY_ALLOWS` out of
`.github/workflows/ci.yml` by hand and CUT IT AT THE VISIBLE WINDOW: `grep -A6` stopped after 6 lines of a
folded `>-` block, so `-A clippy::clone_on_copy`, `-A clippy::manual_div_ceil`, `-A clippy::assign_op_pattern`
and seven others were missing. `cargo clippy --release --workspace --all-targets` then reported 9 `-D warnings`
errors in `gpn-shield/src/blake2s.rs` + `ec_ops.rs` + `pallet-gpn-liveness` — none of which CI has ever
reported, because it allows exactly those lints. Re-ran with the block parsed whole (python over the YAML,
not `grep -A6`) ⇒ **`Finished` in 18.4 s, no warnings**. Lesson: never hand-copy or grep-window a folded YAML
scalar; parse it. A truncated allow-list manufactures a red that does not exist and costs a run's budget.
Same for `cargo fmt --all -- --check` in `gpn-node` ⇒ rc 0.

**Batch: 3 of 5, no cut.** NEW/ready = 337 (GPU-backend alarm, kernel/userspace NVRM pair), 338 (gate
attributes a gap to a host restart), 340 (sealer names a throughput collapse against its own session peak).
All three are code-complete and unshipped; the batch rule needs five (or one critical — none of these is:
peering/AI paths are unaffected). No rows IN-PROGRESS, so nothing to work in §3b. Released 0.3.90 stands
complete and filed: `releases.json` 0.3.90, `archive/0.3.90.md` 62/62 boxes, INDEX row present, node
`system_version` ⇒ 0.3.90.

**Chain/ops evidence.** Cadence gate 14:00:43Z window 401238..401337: mean 15.07 s, max 93.96 s, clause 1
0 violations, clause 2 5 suspect / 0 unexplained, clause 3 observed 1 vs 0.67 expected (p 0.487) ⇒ **PASS**.
Timer next fires 06:31 PT. `gpn_fleet`/AP/provider units up; peers 2.

No bundle, nothing blocked, nothing needing Jeremy. Next run: A0, then the first IN-PROGRESS row — which
appears only when the batch reaches five and §C cuts it.

## 06:10 PT (14:10Z) AUDIT — fixed 1 (disk), 1 known fault unchanged (GPU driver), otherwise clean

**Disk first, as required.** `df -h /` before: **98 G avail / 439 G, 77 % used (22.3 % free)** — under the
25 % "clean immediately" line. After the safe-list cleanup: **104 G avail, 76 % used (23.7 % free)**,
+6.5 G. Sequence (all `lsof +D` idle, no `cargo`/`rustc` running, no release build in flight —
release loop's last run finished `ok`, runner queue only the docs-less Windows job):

| deleted | size | why safe |
|---|---|---|
| `/tmp/v389` (extracted 0.3.89 verification tree) | 1.4 G | re-downloadable from GitHub; >12 h old |
| `/tmp/vcheck` | 998 M | same |
| `/tmp/gpnwin` | 863 M | extracted Windows build; same |
| `/tmp/attest7` | 590 M | attestation bundle copies (tarball+zip+bundles); same |
| `/tmp/gpnlin2` | 465 M | extracted linux build; same |
| `/tmp/gpn-art-0390` | 334 M | 0.3.90 artifact extraction; same |
| `/tmp/gpn-linux.tar.gz`, `/tmp/gpn-windows.zip` | 338 M + 252 M | the duplicated tarballs those dirs came from |
| `/tmp/gpnlinux`, `/tmp/p8c2702..04`, `/tmp/fleet.log` | 104 M + 350 M + 72 M | stale extractions / page-8 captures / old log |
| `~/.cache/gpn-release-cut/*`, `~/.cache/gpn-artifact-verify/*` | 590 M + ~ | re-downloadable caches |

**Deliberately left** (owner-protected or not mine to decide): `~/.ci-cache` **88 G** (gpn-agent-target 72 G,
gpn-node-target 16 G — owner 2026-11-20: stays, report growth), `~/.cache/huggingface` **53 G** (models, in use),
`~/.openclaw/workspace/shared` **15 G** (data), `~/ollama` **8.1 G** (served weights), `~/.openclaw/plugin-runtime-deps`
**1.5 G**, `~/.openclaw/agents/main/sessions` **443 M** (>30 d archive is an owner call — **counted, not deleted**),
`~/gpn-loop/gpn-node/target` **14 G** + `gpn-agent/target/debug` **3.6 G** (build cache; no need at 23.7 % free).
Top five tenants now: `.ci-cache` 88 G · `.cache/huggingface` 53 G · `workspace/shared` 15 G · `gpn-loop/gpn-node/target` 14 G · `~/ollama` 8.1 G.

**What should be running vs what is — clean.** `systemctl --user list-units 'gpn*' --all`: every *enabled*
unit active (fleet, accesspoint, provider, provider-heartbeat, diffusion, finetune, explorer, faucet,
fleet-directive, oracle). No enabled-but-dead unit. `gpn-node.service` is `disabled` (fleet supervisor owns
the node) — expected, not a fault. All timer units: `Result=success`, `ExecMainStatus=0`
(cadence-gate, incident-alarm, deploy-drift, soak-record, runner-watch, canary-auto, pools-refresh, ci-cache-prune, update).
Ports 9944/8092/8093/8099/11434 all LISTEN.

**Chain.** `system_chain` GPN Public Testnet, `system_version` **0.3.90**, `system_health`
`{"peers":2,"isSyncing":false}`; head advanced #401362 → #401373 during the audit (imports at 06:05:53,
06:06:06, … in `journalctl --user -u gpn-fleet`); incident-alarm's own read: `peers=2 height=401373 jobs_seen=256 / ok: no incident conditions`.
`grep -iE "panic|Reason:|Incompatible pruning|taskkill" ` over the last 300 `gpn-fleet` lines: **0 matches**.
Access point `GET :8092/v1/models` lists 6 ollama models; `/jobs` served by :8092. Heartbeat `{"status":"ok"}`,
dashboard :8099 → 200.

**Box 1 (SSH).** `(Get-Process gpn-node).Path` ⇒ `C:\gpn\data\update\current\gpn-node.exe`,
`system_version` ⇒ **0.3.90** — same version as this host and as published.

**Updater.** `~/.gpn/update/update-attempts.json` last entry: 0.3.90, `outcome: "confirmed"`, `attempts: 1`,
`reason: ""` (release_id b7211a89…). Release loop `cron runs`: last 4 runs `status: ok`, none timed out.

**Release record — consistent.** site `releases.json` ⇒ `0.3.90` (published 2026-12-02T09:12:58Z);
`docs/releases/INDEX.md:8` has the 0.3.90 row; `docs/releases/archive/0.3.90.md` exists (59,778 B);
`GPN-LIST.md` rows 332–336 `COMPLETE 0.3.90`; tree `gpn-agent/Cargo.toml`/`gpn-node/Cargo.toml` = 0.3.90;
running node (this host and box 1) = 0.3.90. No mismatch.

**The one fault — unchanged, already escalated, NOT mine to fix.**
`nvidia-smi` ⇒ `Failed to initialize NVML: Driver/library version mismatch`; kernel `NVRM version … 580.178.04`,
userspace `libnvidia-ml.so.580.196.07` (`/proc/driver/nvidia/version` vs the .so symlink); kernel log repeats
`NVRM: API mismatch: the client 'nvidia-smi'`. GPU providers (diffusion/finetune/provider) are up but on CPU;
`/status` reports `gflops_measured 823 … gflops_conditions: idle`, node seals on CPU light-cache. This is
`NEEDS-TRIAGE ROW-337-driver` (raised 2026-12-02 02:2xZ): the fix is `modprobe -r`/reboot (Xorg on `:0` holds
the card), which is an owner window — an unattended reboot of the host that also runs the AP + AI provider is
not an auditor action. Nothing new to escalate; noted here so the 6-hourly record keeps the number.

**Remaining / decided:** nothing else. Disk is at 23.7 % free (above the 20 % stop line) with the only growth
in owner-protected tenants; no [TRIAGE] from me beyond the already-filed ROW-337.

## 06:2x PT (14:2xZ) — 04:30 gate FAIL ATTRIBUTED (box 1 GPU at 1/38 rate); row 340 filed + sealer rate-collapse WARN landed; no bundle (3/5)

**A0/CI:** HEAD `6139d0f7` is a docs commit ⇒ no `ci.yml` run. Run `46879954578` (head `92ea07c3`):
`fmt + clippy` success, `secret-scan` success, `Build + unit tests (linux)` success (13:06Z),
`Build + unit tests (windows, self-hosted)` still `in_progress` since 12:37:53Z (~80 min — normal for
the single runner; not waited on, and nothing this run needed from it).

**Bundle:** 0 `IN-PROGRESS`, 2 `NEW` (337, 338) ⇒ after this run **3 ready fixes, 5 needed** — the
five-or-one-critical rule still forbids a bump. No version cut.

**The useful work — the 04:30 gate failure is now explained, and the explanation is on the other box.**
`gpn-cadence-gate` FAILed at 04:30:13 on window `400901..401000`: `FAIL #400982 -> #400983 183.88 s
(11.39x) — nothing in the node's output explains it`. Measured this run:
- chain time from `state_getStorage(Timestamp::Now)`: `#400982` = `12:19:34.681Z`, `#400983` =
  `12:22:38.561Z` ⇒ **183.88 s**, so the gap is real chain time, not a gate artefact.
- this host: `Prepared block for proposing at 400982` at 04:19:34, then Idle beats only, **no
  `sealer:` line at any point** — it has been on the CPU fallback since the 0.3.90 restart
  (`GPU miner unavailable (no OpenCL platforms…)`, `CPU light-cache miner online`, 01:52:14) and has
  sealed **0** blocks since, while `nvidia-smi` still answers `Failed to initialize NVML:
  Driver/library version mismatch` (row 337).
- box 1 over SSH: its own sealer beats name the mechanism — `still searching template 0xe7f559d1…
  after 167.7s (92 nonce window(s) searched, 0.6 Mhash/s measured over the last 20.8s, no seal yet)`.
  The whole day's rate series from that log: 8.40 steady 02:03–04:03, **22.60** 04:05–04:08, **0.9 →
  0.3** 04:14–04:27, **22.60** 04:28–04:32, 8.7–8.8 after 04:33. Ruled out in the gap window: no
  System event of any kind 04:10–04:30 (`count=0`), no `nvlddmkm`/Display/Kernel-Power/WHEA, boot is
  2026-11-10. Only correlating event: a **1-second** `miner parked: GPU yielded to an AI job`
  (04:17:29) → `miner resuming: GPU is free again` (04:17:30) while the card stayed slow for ten more
  minutes.

**Filed row 340** (NEW) with that evidence and the labelled hypothesis that caused it: the
fine-tune/ML providers do GPU work without the one-GPU-one-job guard — `gpn_finetune.py:65` is
`.to("cuda")` and only `gpn_llm_provider.rs` / `gpn_diffusion_provider.rs` ever acquire
`GpuYieldGuard`.

**Code landed for it (unshipped):** `SealWatch` keeps the session peak and WARNs
`sealer: throughput collapsed — 0.6 Mhash/s …, 37.7x below this session's 22.6 Mhash/s peak …` at most
once per 5 min, never for a card with no ≥1 Mhash/s history. `cargo test --release --bin gpn-node --
seal_watch` ⇒ **11 passed / 0 failed** (2 new tests, both impossible to pass on the old tree),
`cargo fmt --all -- --check` clean, `cargo clippy --release --all-targets` with ci.yml's
`CLIPPY_ALLOWS … -D warnings` ⇒ clean (the first pass caught `map_or` ⇒ `is_none_or` — the exact lint
that turned main red on row 337).

**Still open / unchanged:** this host keeps sealing nothing until the 580.178.04 kernel module is
replaced (root + Xorg session on `:0`, `docs/NEEDS-TRIAGE.md` ROW-337-driver); box 1's GPU rate states
are the chain's single point of failure while that is true.

**No blocking decisions.**

## 05:5x PT (13:5xZ) — no IN-PROGRESS, batch still 2/5; row 337's code half proven by test (9/9); cadence gate PASS; CI windows job still building

**A0/CI:** HEAD `4c9a9ef6` docs-only ⇒ no run (paths-ignore). Run `46879954578` (head `92ea07c3`):
`fmt + clippy` **success**, `secret-scan` **success**, `Build + unit tests (linux)` **success**
(13:06Z), `Build + unit tests (windows, self-hosted)` still `in_progress` since 12:37:53Z (~73 min —
normal on the single runner). Not waited on, not cancelled (nothing this run needs from it).

**Bundle:** 0 `IN-PROGRESS`, 2 `NEW` (337 GPU-backend alarm, 338 cadence-gate restart attribution),
both non-critical ⇒ five-or-one-critical rule forbids a bump. Code for both is landed and unshipped.

**Evidence added for row 337's code half (the useful work of this run):**
- `cargo test --bin gpn_node -- tests::a_missing_backend_record_reads_unknown_not_a_guess
tests::the_dashboard_doc_carries_the_pair_that_explains_the_fallback` ⇒ **2 passed** (dashboard read
side: absent record ⇒ `backend=unknown`, and the NVRM pair is surfaced verbatim).
- `cargo test -p gpn-node miner_backend_tests` ⇒ **7 passed, 0 failed**
(`service::miner_backend_tests::*`: NVRM line parse, malformed/absent ⇒ None, userspace picks the
newest lib, classification distinguishes no-card / split-driver / failed-backend, record carries
the record carries every field the dashboard+alarm read, repeatable CPU line names the version pair).
This is the first executed proof of that landed code; it was previously only asserted in the list row.

**Evidence refresh:** `check-block-cadence.py --self-test` ⇒ **16/16 PASSED**; live
`--blocks 100 --journal-unit gpn-fleet` on `401146..401245` ⇒ **PASS** — mean 17.65 s, max 73.60 s,
clause 1 zero violations (ceiling 203.0 s), clause 2 2 suspects / 0 must-explain / 0 unexplained,
clause 3 observed 0 vs 0.67 expected. `releases.json` still serves 0.3.90 (published 09:12:58Z) and
this host's RPC `system_version` = `0.3.90`.

**Open, unchanged:** row 337's environment is still broken — `/proc/driver/nvidia/version` =
`580.178.04` vs installed `nvidia-driver-580-open 580.196.07`, so the node seals on CPU. Restoring the
GPU needs root + the Xorg session on `:0` (reboot window) — owner-scheduled in
`docs/NEEDS-TRIAGE.md` ROW-337-driver. The code half does not wait on it.

**No blocking decisions.**

## 05:2x PT (13:2xZ) — no IN-PROGRESS, batch still 2/5; live cadence gate PASS; CI windows job still running

**A0/CI:** HEAD `a7792bf8` docs-only ⇒ no run. Run `46879954578` (head `92ea07c3`): `fmt + clippy`
**success**, `Build + unit tests (linux)` **success**, `secret-scan` **success**; `Build + unit tests
(windows, self-hosted)` still `in_progress` ~1 h in (normal, single runner). Not waited on.

**Bundle:** 0 `IN-PROGRESS`, 2 `NEW` (337, 338) ⇒ five-or-one-critical rule forbids a bump. Both
rows' code is landed and unshipped; their live proof needs the next release.

**Evidence refresh:** live `check-block-cadence.py --blocks 100 --journal-unit gpn-fleet` on
`401075..401174` ⇒ **PASS**: mean 18.10 s, max 73.60 s, clause 1 zero violations, clause 2
3 info gaps / 0 must-explain / 0 unexplained (restart attribution armed). Self-test still 16/16.
Fleet on 0.3.90 (`system_version`), `releases.json` serves 0.3.90.

**Row 337 environment unchanged:** `nvidia-smi` still `Failed to initialize NVML: Driver/library
version mismatch` (userspace 580.196 vs kernel module 580.178.04) — host keeps mining CPU-side;
reboot window still awaiting owner (NEEDS-TRIAGE).

## 04:58 PT (12:58Z) — the RED is gone: `fmt + clippy` green on `92ea07c3`; no bundle (2 NEW < 5)

**A0/CI:** HEAD `97bd8335` is docs-only ⇒ no run for it. Run `46879954578` (head `92ea07c3`, the
fmt/clippy fix) is `in_progress`: **`fmt + clippy` = `completed/success`** — the 04:2x red is cleared
and the fix validated. `Build + unit tests (linux)` and `Build + unit tests (windows)` still running
(40 min in; normal for the single self-hosted runner). Not waited on, not cancelled — nothing this
run needs from them.

**B/0.3.90:** already closed (previous runs): checklist `archive/0.3.90.md` 62/62 ticked,
`releases.json` serves 0.3.90 (published 09:12:58Z), node `system_version` ⇒ `0.3.90`. Nothing to tick.

**Bundle:** 0 `IN-PROGRESS`, 2 `NEW` (337 GPU-backend alarm, 338 cadence-gate restart attribution),
both non-critical ⇒ five-or-one-critical batch rule forbids a bump. Code for both is landed and
unshipped; their live proof needs the next release.

**Evidence refresh for the queued rows (the run's useful work):**
- `check-block-cadence.py --self-test` ⇒ **16/16 PASSED** (incl. the new restart-attribution cases:
only an in-gap stop/start explains a gap, and no restart evidence keeps it unexplained).
- Live 100-block window `401005..401104`: **PASS** — mean 15.15 s, max 72.57 s, clause 1 zero
  violations (ceiling 174.3 s), clause 2 four info gaps all below the significance threshold,
  clause 3 observed 0 vs 0.67 expected. Chain cadence healthy without attribution noise.

**Open, unchanged:** this host's GPU is still dead to new processes (row 337 driver mismatch,
owner-scheduled in `docs/NEEDS-TRIAGE.md` ROW-337-driver — reboot or restore the Xorg-held module).
Node mines on CPU; cadence still passes.

**No blocking decisions.**

## 04:3x PT (12:3xZ) — no bundle (2 NEW < 5); superseded RED run cancelled so the fmt fix can build

**A0/CI:** HEAD `0f3a1054` is docs-only ⇒ no run for it. The fmt+clippy fix `92ea07c3` has run
`46879954578` = `queued` (created 12:19:35Z) — not waited on, per rule. The superseded red run
`46873552975` (head `3eb40337`, `fmt + clippy` job already `failure` at 12:18) was still
`in_progress` on the single self-hosted runner, so it was **cancelled** (API 202, now
`completed/cancelled`) to unblock the fix's run. That cancellation says nothing about `3eb40337`'s
status — its failure was already read and fixed in `92ea07c3` (previous run's log).

**Bundle:** 0 `IN-PROGRESS`, 2 `NEW` (337 GPU-backend alarm, 338 cadence-gate restart attribution),
both non-critical ⇒ batch rule forbids a bump. Both rows' code is already landed and unshipped;
their live proof needs the next release, which is correct.

**No blocking decisions.**

## 04:2x PT (12:2xZ) — CI was RED on fmt+clippy: row 337's code landed unformatted; fixed in `92ea07c3`

**A0/CI:** HEAD `0995f306` is docs-only ⇒ no run exists for it. But run `46873552975` (head `3eb40337`,
`queued` overall) had job `fmt + clippy` = **`completed/failure`** on this host. Not a docs push
starting a build: the pushed range `c2a1eb65...3eb40337` carries `scripts/check-block-cadence.py`
(commit `39de5c8b`), so `paths-ignore` is intact — this is the row-337 code.

**Failure read:** `cargo fmt --all -- --check` diffs in `gpn-node/node/src/service.rs` (3666, 3707,
4829, 4867, 4910) — `c2a1eb65` touched 447 lines there and never ran rustfmt. Formatted, then
clippy surfaced the next one: `error: this map_or can be simplified --> node/src/service.rs:4020:39`
(`-D warnings`). Classified: **our code** (unformatted/unlinted commit, not environment).

**Fix + proof (`92ea07c3`, pushed once):** `cargo fmt --all`, then `is_none_or` for the `map_or(true, …)`;
`cargo fmt --all -- --check` clean in `gpn-node` and `gpn-agent`; `cargo clippy --release --workspace
--all-targets -- <ci.yml CLIPPY_ALLOWS> -D warnings` ⇒ `Finished` no warnings (and the agent's
`--all-targets` too). CI dispatched for the new sha; not waited on.

**Checklist/bundle:** 0 `IN-PROGRESS`, 2 `NEW` (337, 338), both non-critical → five-or-one-critical
batch rule still forbids a bump. 0.3.90 verified complete this run: `releases.json` serves it
(published 09:12:58Z), `canary.json` proves it (job 6617, ok/job_served true), a node reports
`system_version` ⇒ `0.3.90`, checklist archived 62/62 ticked, INDEX row present, rows 332-336 COMPLETE.

**Open, already triaged:** this host's GPU has been dead to new processes since 00:40Z (userspace
580.196.07 vs loaded module 580.178.04; `nvidia-smi` ⇒ `Failed to initialize NVML: Driver/library
version mismatch`) and the node mines on CPU — the 04:00 PT cadence gate still PASSes (mean 16.35 s,
max 4.48×), so the chain is degraded but healthy. No passwordless sudo here, so the module reload is
not mine to perform; `NEEDS-TRIAGE.md` ROW-337-driver already puts it in front of Jeremy (recommend B).

## 04:03 PT (12:03Z) — no bundle (2 NEW < 5); row 339's live claim confirmed by the timer

**A0/CI:** HEAD `3eb40337` (docs/loop) — run `46873552975` `pending` 21 min (scheduled CI, `head_sha`
is main's tip). No conclusion, so not blocking and not read: docs commits change nothing buildable.

**Checklist/bundle:** 0 `IN-PROGRESS`, 2 `NEW` (337 unattended driver upgrade → silent CPU fallback,
338 restart invisible to the cadence gate), both non-critical → the five-or-one-critical batch rule
still forbids a bump. Both code halves are already on `main` and unshipped; 3 more real fixes needed.

**Evidence added, no new code.** Row 339 claimed "live on push" from a replay of a window that had
already failed. This run waited for the 30-min timer to prove it on its own:
`04:00:26 PT` run over blocks 400790..400889 (mean 16.35 s, max 73.32 s) ⇒ **exit 0, RESULT: PASS**,
`clause 2 (> 3x mean reported, > 7.59x mean must be explained): 6 suspect gap(s), 0 must-explain,
0 unexplained`; the six ordinary 3.0–4.5× gaps print as `info … memoryless tail`, and
`~/.gpn/cadence-gate.state` ⇒ `{"exit":0,"violations":0,"must_explain":0}`. The 03:00 and 03:30 runs
FAILed on the same file; nothing changed in between but the 03:40 fix. Row 339 evidence column now
carries that line.

**Observation:** the new window's mean rose to 16.35 s with the max at 4.48×, consistent with the
documented three-miner state (row 337: this host on the CPU miner since 01:51) — no new stall.

## 03:40 PT (11:40Z) — row 339 filed+fixed: the cadence gate was failing healthy chains (tooling, live on push)

**A0/CI:** HEAD `c2a1eb65` (row 337) — CI run `46871122471` `pending` at 11:37Z, 12 min in,
single-runner queue. Not a conclusion, so not blocking; it is a code sha, so it will be read
next run.

**Checklist/bundle:** 0 `IN-PROGRESS`, 2 `NEW` (337, 338), both non-critical → the five-or-one-critical
batch rule still forbids a bump. No box to tick, so the run went to data collection, which is what
the batch rule asks for while a batch fills.

**Found and fixed a false-alarm generator.** The 03:30:26 `gpn-cadence-gate` run FAILed clause 2 on a
single 68.82 s gap (#400716→#400717) at 5.78× the mean with "nothing in the node's output explains
it". That gap is ordinary Poisson: in 99 gaps a memoryless chain produces `99·e^-5.78 = 0.31` such
gaps, i.e. P(≥1) = 0.27 — the gate's own clause 3 printed `P(X>=1) = 0.487`. The 03:00:52 run failed
harder: mean 15.51 s, 6 suspects, 5 unexplained (50.6, 55.2, 66.0, 76.8, 56.8 s) — and `99·e^-3 ≈ 5`
is exactly what a healthy chain produces in that band.

Root cause: clause 2 required a logged cause for *every* gap above 3× the mean, while the script's
own docstring argues that a fixed ratio measures the arrival process rather than us. So the gate
FAILed most half-hours on a chain with no stall in it — alarm noise that would have hidden the real
case (row 218's 153 s silent stop).

Fix (`39de5c8b`, `scripts/check-block-cadence.py` + its caller `cadence-gate-watch.sh`): the
must-explain threshold is now derived from the sample size — `−ln(EXPLAIN_ALPHA/n)` = 7.59× for 99
gaps, 4.38× for 4 — mirroring clause 1's existing false-alarm budget; gaps between the 3× reporting
floor and that ratio are printed as `info … memoryless tail` and never fail. The 153 s stop is
unaffected (9.3× at a 16 s mean, still above the threshold, still FAILs when unexplained). The
wrapper's state file now carries `must_explain` alongside `violations`.

Evidence: self-test **16/16** (new: five ordinary 3–5× gaps PASS; a 9.3× silent stop with an
unrelated log still FAILs; threshold shrinks with window size); the *same* live window
400714..400813 that FAILed at 03:30 re-renders as `4 suspect gap(s), 0 must-explain, 0 unexplained`
⇒ **PASS**, and `cadence-gate-watch.sh` exits 0 with `"violations": 0, "must_explain": 0`.
Row **339** filed COMPLETE with that evidence. No version was bumped: scripts are read from the repo
by the 30-min timer, so the fix is live on push.

**Observation for the batch, not a new row:** this host's share of block authoring is still down
(GPU on the CPU miner since 01:51, `docs/NEEDS-TRIAGE.md` ROW-337-driver, owner option A/B/C), and
the window mean fell to 13.44 s from 15.51 s with 3 gaps in the 5–6.3× band — consistent with three
miners instead of four-ish, not with a new stall.

## 03:25 PT (11:25Z) — row 337 code half landed; no bundle (2 NEW < 5); GPU still split, owner-scheduled

**A0/CI:** HEAD `4ae4c476` is a docs-only sha — 0 workflow runs for it (docs commits do not build,
by design). No red to work.

**Checklist/bundle:** 0 `IN-PROGRESS`; 2 `NEW` (337, 338), both non-critical (AI up, peering healthy,
2 blocks unaffected in substance) → batch rule (five-or-one-critical) forbids a bump. No checklist,
no box to tick.

**Worked row 337's queued code half (unshipped — rides the next batch).** The host's GPU has been on
the CPU miner since the 01:51 restart and the only trace was one boot line; the dashboard said
`gpu: … RTX 4060` beside `gpu_vram_gb: 0.0` and nothing named the backend.

- `gpn-node/node/src/service.rs`: every miner start writes `<base>/miner-backend.json`
  (`backend`, `gpu_present` from PCI vendor `0x10de` + display class, `cause`
  ok/no_gpu/driver_module_mismatch/gpu_backend_failed/gpu_dag_failed/gpu_error,
  `kernel_driver` from `/proc/driver/nvidia/version`, `userspace_driver` from installed
  `libnvidia-*.so.<ver>`). A split driver is named at boot:
  `NVIDIA driver is split: loaded kernel module 580.178.04, userspace 580.196.07 — NVRM API
  mismatch`; the CPU fallback repeats every 30 min (`still online after N min … sealing at CPU
  speed`); a GPU erroring mid-run reports `GPU backend failing for Ns — no batch is completing`.
- `gpn-agent`: `/api/status` gains `miner_backend`, rendered on the dashboard beside the card
  (`⚠ CPU fallback · driver_module_mismatch`), "unknown" when there is no record — never guessed.
- `scripts/incident-alarm.py`: fourth condition `gpu_backend_unusable`, 10-min hold, ALARM line
  naming the version pair; silent for `no_gpu`, for a healthy `opencl` backend, and for a node
  with no record.
- **Tested, not asserted:** `cargo test --release -p gpn-node --bin gpn-node miner_backend_tests`
  ⇒ **7 passed**; `cargo test --bin gpn_node backend` ⇒ **2 passed**;
  `scripts/tests/test-incident-alarm.py` ⇒ **54 checks, 0 failed**; `incident-alarm.py --dry-run`
  against the live host ⇒ `ok: no incident conditions` (old binary has no record — correctly
  silent, not a false alarm).

**GPU:** unchanged, owner-scheduled (`docs/NEEDS-TRIAGE.md` ROW-337-driver): loaded module
580.178.04 vs userspace 580.196.07; a reload/reboot is all it needs. The live half of row 337 is
earned by the next release — this host is the exact failing state, so its first start on that
binary must log the pair and the alarm must fire.

## 03:05 PT (11:05Z) — row 338 code half landed (`a7013296`); no bundle (2 NEW < 5); GPU still on CPU, owner-scheduled

**A0/CI:** HEAD `a737fcb6` check-runs ⇒ `Workers Builds: gpn-coin` `completed/success` (docs-only sha).
No red to work. `a7013296` had no check-runs yet when this run ended — noted, not waited on.

**Checklist/bundle:** 0 `IN-PROGRESS`; 298 `COMPLETE`, 5 `BLOCKED`, 2 `AWAITING-OWNER`, **2 `NEW`
(337, 338)**. Batch rule (2026-11-25) forbids opening a version for <5 non-critical items, and both
are non-critical (AI up, peering healthy), so no bump, no checklist, no box to tick.

**Worked the queued row 338 (code half, unshipped — rides the next batch).** The 02:00:53 gate called
two gaps "nothing in the node's output explains it"; both were our own 0.3.90 restart. Root cause in
the gate, not the node: it read the journal in the default short format, whose lines start
`Dec 02 01:51:50` with no ISO date, so `parse_log_lines` skipped **every** systemd `Stopping`/
`Started` line — the restart was invisible by construction.

- `scripts/check-block-cadence.py`: journal read now `-o short-iso`; new `parse_restart_events()`
  (`Stopping|Started <unit>.service`, `version X.Y.Z`, `block sealing is PAUSED`) and a restart cause
  in `analyse()` naming stop/start times, version, and the PAUSED span.
- **Tested, not asserted:** self-test **14/14** (4 new cases incl. restart-outside-gap and
  stop-without-start). Replayed the real `gpn-fleet` journal 01:48–01:57 over the real 131.37 s gap ⇒
  `ok #400423 -> #400424 131.37 s (7.77x) — explained: host restart: stopped 01:51:50 / started
  01:51:50; version 0.3.90; sealing PAUSED 01:52:43..01:53:13`, RESULT **PASS**.
- **No masking:** the live window (no restart in it) still FAILs with **5 unexplained gaps**
  (#400574→575 50.56 s, #400602→603 55.20 s, #400604→605 66.01 s, #400612→613 76.77 s,
  #400628→629 56.79 s), and the caller `cadence-gate-watch.sh` ran end-to-end writing state
  (exit 1, violations 5). Those gaps are the CPU-mining degradation, not restarts.

**GPU:** still broken and unchanged — `/proc/driver/nvidia/version` **580.178.04** vs userspace
**580.196.07** (`nvidia-smi` ⇒ `Failed to initialize NVML: Driver/library version mismatch`). On-disk
module for 7.0.0-44 is 580.196.07, so a reload/reboot is still all it needs; that stays owner-scheduled
per `NEEDS-TRIAGE.md ROW-337-driver` (recommendation B). Row 337's code half (alarm + repeatable CPU-
fallback WARN) is still queued.

## 02:36 PT (10:36Z) — CI green on HEAD; 0.3.90 closed; no bundle (2 NEW < 5, neither critical)

**A0/CI:** `67d6dd7a` check-runs ⇒ `Workers Builds: gpn-coin` `completed/success`. No red to work.

**0.3.90:** checklist archived 62/62, `releases.json` serves `0.3.90` (`published_at 2026-12-02T09:12:58Z`),
running node `system_version ⇒ "0.3.90"`; rows 332–336 already `COMPLETE 0.3.90`; `INDEX.md` row present.
Nothing to tick.

**Bundle:** zero `IN-PROGRESS`; only 2 `NEW` (row 337 GPU silent-downgrade alarm, row 338 cadence-gate
restart attribution). Batch rule needs five (or one critical). Neither is critical: AI is up and answering
(`POST :8092/v1/chat/completions` ⇒ `Ok.` in 1.9 s, `channel_charge` present) and peering is healthy
(`system_health` peers 2, not syncing). So no version opened — waiting for the batch to fill.
GPU restore remains owner-scheduled (NEEDS-TRIAGE ROW-337-driver, option B); the code half rides the next batch.

## 02:25 PT (10:25Z) [TRIAGE] — 0.3.90 filed and confirmed live; the GPU fell off this host at 00:40 and the fleet has been mining on the CPU since 01:51

**CI first:** no run for HEAD `c92ec5a9` (docs-only sha, expected — `total_count: 0`).

**Checklist state:** 0.3.90 has no open boxes (archived, `INDEX.md` row present), `releases.json` serves
`0.3.90` (`published_at 2026-12-02T09:12:58Z`) and the running node answers `system_version ⇒ "0.3.90"`.
No item is `NEW` or `IN-PROGRESS` (only 5 `BLOCKED` and 2 `AWAITING-OWNER`), so there was no bundle to
open — per the batch rule the run went to measurement instead. Rows 332–336 are already `COMPLETE 0.3.90`.

**What the measurement found (this is the real content of the run).** The 02:00:53 cadence gate FAILed
clause 2 twice with `nothing in the node's output explains it` (`131.37 s / 8.90x`, `60.38 s / 4.09x`).
Both gaps sit in 01:51–01:56 — our own update window — and chasing them uncovered a live fleet
degradation:

- `dpkg` upgraded the NVIDIA userspace **580.178.04 → 580.196.07 at 00:40:11–00:40:39Z**; the kernel
  module loaded at boot stayed **580.178.04**, so every new client fails the ABI check
  (`NVRM: API mismatch: the client 'nvidia-smi' … 580.196.07 … module … 580.178.04`, kernel log 00:41:01).
- The running node kept its old libraries mapped, so mining was fine until the update restarted it at
  01:51:50. The new process logged, once: `GPU miner unavailable (no OpenCL platforms:
  CL_PLATFORM_NOT_FOUND_KHR); falling back to CPU light-cache miner`.
- Measured cost: this host (`0x664c6e12…`) went from **37.4 % → 10.8 %** of blocks (400280..400378 vs
  400380..400481, author digests read from the chain), and the retarget at #400481 read
  `avg_ms 26535` against 15 000 ms. Dashboard: `gpu: … RTX 4060` beside `gpu_vram_gb: 0.0`.
- The 131 s gate gap is now fully attributed: `Stopping gpn-fleet.service` 01:51:50 → `version 0.3.90`
  01:51:51 → `sealing is PAUSED` (0 peers) 01:52:43 and 01:53:13 → first peer 01:53:26 → #400423
  01:53:47. `no run`/`nothing explains it` was the gate not seeing its own restart.

**Filed:** row **337** (silent CPU downgrade: no alarm, one boot line, indistinguishable from "no GPU")
and row **338** (the gate must attribute a gap to a host restart — "restart" is already in its own
accepted-cause list). **[TRIAGE]** `docs/NEEDS-TRIAGE.md` ROW-337-driver: restoring the GPU needs root
(`modprobe -r nvidia*` + probe-restart, or a reboot); sudo needs a password here and the Xorg session on
`:0` holds the card, so it is owner-scheduled. Recommendation: B (a deliberate window), chain degraded
but sealing.

**Nothing else ticked** — no checklist was open, no version opened (0 ready fixes ⇒ batch waits).

## 02:30 PT (10:30Z) 0.3.90 CLOSED — 62/62, canary bridged, box 1 updated itself, checklist filed

**CI first:** no run for HEAD `a6f50c88` (docs-only sha, expected).

**Boxes ticked (23): §5** second-miner re-proof; **§7b** GitHub+mirror+`network.json`, surface agreement,
capability box n/a; **§7c** all four (canary proof generated from the running node, published, live twice,
non-canary node updated unattended); **§8** all four (`--verify-published` exit 0, anonymous download,
sha256/size, docs stamps); **§9** all four; **§10** three; **§10b** two; **§0b** filing; rows 332–336
marked COMPLETE 0.3.90.

- Deploy: canary (this host) updated itself 01:52 — `confirmed 0.3.90 is running`; new onchain job #6617
  (`Completed`) ⇒ `canary-auto.sh` ⇒ commit `37fc3194`, `canary.json` serves 0.3.90 twice.
- Box 1: its 01:41 tick was `HELD here … proof is for 0.3.89`; the next tick after the proof went
  `downloading → installed → copied 68 binaries → CONFIRMED 0.3.90 after 128 s`, no hand-copying.
- Second miner on box 1 (0.3.90): one Ergo card ⇒ `state:"mining"`, lolMiner pid 44520, AUTOLYKOS2
  device 0 — then disabled again so box 1 stays a build box.
- Note: PowerShell on box 1 is in the `Access is denied.` outage class again; all of the above was done
  through `ssh … cmd /c`, which works. Body must arrive via `curl --data-binary @-` on stdin (a quoted
  `-d` silently stored `{}` and still answered `ok:true`).
- Cadence gate at 02:00:53 still FAILed clause 2 on two 0.3.89-era gaps (131.4 s / 8.90x, 60.4 s / 4.09x)
  — pre-fix binary; clause 1 clean. Next 0.3.90 gate run is the one to read for row 336.

Checklist filed: `docs/releases/archive/0.3.90.md`, INDEX row added, timing recorded (`0.3.90.json/.md`).

No [TRIAGE].

## 01:31 PT (09:31Z) §7b box 1 — site surfaces now show 0.3.90 (39/62)

**CI first:** run on main's HEAD `0ce22d06` = docs-only, `actions/runs?head_sha` → `total_count: 0` (expected).

**Box ticked (1):** §7b "gpncoin.ai serves the new version". It was NOT satisfied: `scripts/check-site-version.sh`
exited 1 with `/download fallback literal 0.3.89` and `/docs/downloads stamp 0.3.89` (releases.json already
served 0.3.90 twice). Fixed in `237251a1` — download.html `#current-release` literal, docs/downloads and
docs/run-a-node "Verified against" stamps (height 400,318, spec 55, sizes 354,283,864 B linux / 264,053,051 B
windows, re-checked anonymously against the manifest). Cloudflare deployed within ~90 s; the check now exits
0 with every surface at 0.3.90.

**Next run:** §7b box 2 (GitHub + mirror + network.json), box 3 (binary `--version` agreement), then §7c
canary publish (canary.json still 0.3.89, which matches the running node — it becomes 0.3.90 only when a node
actually updates).

No [TRIAGE].

## 01:20 PT (09:20Z) RELEASE 0.3.90 PUBLISHED — §7 cut+publish ticked (38/62)

**CI first:** run on main's HEAD `763d923f` = docs-only, `total_count: 0` (expected, paths-ignore).
The release-gating run `46827711985` on `d6c0e7b9` was `in_progress` when the loop started (78 min
in) — did NOT cancel it: box 1 showed live `cargo`/`rustc` churn throughout (step 7 `gpn-node`
green at 08:20Z, step 8 `gpn-agent` compiled 08:20–09:03Z), so it was slow, not stalled. Concluded
**success** 09:03:03Z.

**Boxes ticked (3):** §7 `release-cut`, `network.json`, `releases.json` twice.

- `scripts/release-cut.sh --version 0.3.90 --timeout 300` → **exit 0**, commit `0941cf4c`, last line
  `released 0.3.90 — https://gpncoin.ai/releases.json`. Artifact-carry-codes gate OK on both
  platforms (5/5 markers each), mirrored to `crewlyllc/gpn_coin`, anonymous range GET 206 for both
  assets, sha256 matches the signed manifest.
- `releases.json` ⇒ `0.3.90` on two polls 10 s apart (linux `b7211a89` 354,283,864 B; windows
  `108a3543` 264,053,051 B). `network.json` `latest_version` 0.3.90.
- Previous run's ABORT was correct and is now cleared: it refused to sign `6ad5e50c` (docs-only,
  no run) while ancestor `d6c0e7b9` was unverified. No code change was needed.

**Next run:** §7b (surfaces), §7c (canary publish — the fleet cannot auto-update until it lands),
then §8/§9 (deploy + the second-miner Windows re-proof that §5 is waiting on).

No [TRIAGE].

## 00:10 PT (08:10Z) AUDIT — fixed 4 (disk), otherwise clean

**Disk first: 107 G free (75 % used) → 113 G free (73 % used).** Free was 24.4 %, i.e. under the
25 % trigger, so the safe list ran. Deleted, all with `pgrep -x cargo`/`rustc` empty and `lsof +D`
clean: `~/.cache/gpn-release-cut` 590 M (re-downloadable), `/tmp/p8c2700` 209 M + `/tmp/p8c2701`
145 M (0.3.88-era scratch, >12 h old), `~/gpn-loop/gpn-agent/target/debug` 5.6 G (incl. 1.6 G
incremental; release artefacts and `~/.ci-cache` untouched per owner decision). Deliberately left:
`~/.cache/huggingface` 53 G, `~/ollama` 8.1 G, `~/.ci-cache` 87 G (`gpn-agent-target` 71 G +
`gpn-node-target` 16 G, hottest cache — prune unit skips when hot), `/tmp/{v389,gpnwin,attest7,
gpnlin2,gpn-art-0390,gpn-*.tar.gz,zip}` 3.7 G — all 4–9 h old and the Windows release runner is
`busy: true`, so they may be live verification copies; and `~/.openclaw/workspace/shared` 15 G.

**Top five consumers (post-clean):** `~/.ci-cache` 87 G · `~/.cache` 54 G (huggingface 53 G) ·
`~/.openclaw` 17 G (workspace/shared 15 G, plugin-runtime-deps 1.5 G, agents/*/sessions 444 M,
cron/runs 34 M) · `~/ollama` 8.1 G · `/tmp` 4.7 G.

**Services:** `systemctl --user list-units 'gpn*' --all` — every enabled unit active; no
enabled-but-dead. Ports 9944/8092/8093/8099/11434 all LISTEN. AP `GET /v1/models` lists 5 models;
heartbeat `GET :8093/health` ⇒ `{"status":"ok"}` and `/status` reports `disk_free_pct 25`,
capabilities LLM/Image/Video/ML/FineTuning/Audio; dashboard :8099 ⇒ 200.

**Chain:** `system_chain` = "GPN Public Testnet", `system_version` = 0.3.89, `system_peers` = 2,
height 400000 → 400006 across this audit (advancing). GPU: RTX 4060, 1552/8188 MiB, 100 % util.

**Logs:** `journalctl --user -u gpn-fleet -n 300` — 300 lines, zero matching
panic/`Reason:`/restart/`Incompatible pruning`/taskkill/error. `~/.gpn/update/update-attempts.json`
last row: 0.3.89, `outcome: confirmed`, `attempts: 1`, empty reason. `journalctl --user -u gpn-update`
last apply 18:13Z `confirmed 0.3.89 is running`. Release loop (cron feff1358) last two runs `status: ok`.

**Consistency:** site `releases.json` version 0.3.89 == running node 0.3.89 == box 1
`system_version` 0.3.89 (`C:\gpn\data\update\current\gpn-node.exe`, 1 process) == GPN-LIST rows for
0.3.89 all COMPLETE. `docs/releases/INDEX.md` row 0.3.89 present, `docs/releases/archive/0.3.89.md`
present. Local HEAD `ba5e47cb` == origin/main, working tree clean, no uncommitted soak doc.

**Observation, not a fault:** swap is 2.0 G/2.0 G used while `available` memory is 25 Gi and load
3.8–5.3 — pages parked, no reclaim pressure. Worth watching, no action.

**Remaining:** nothing needing an owner decision. 0.3.90 §7 cut sits refused by the CI gate until
run `46827711985` finishes; that is the release loop's job, unchanged.

## 23:57 PT (07:57Z) — 0.3.90 §5 7/8 + §6 complete on BOTH platforms (windows zip verified on box 1); §7 cut attempted, refused by the CI gate, retry next run

**A0 (CI):** run `46827711985` on `d6c0e7b9` is live, not waited on. Windows release build
`46830791844` concluded **success** at 07:39Z, so the artifact work below could proceed.

**Boxes ticked this run (all with pasted evidence):**
- §5 attestation-for-the-published-digest: `windows-latest` asset `gpn-windows.zip` 264,053,051 B,
  API digest `sha256:108a3543…d7db`; downloaded with `Accept: application/octet-stream` (the first
  1,812 B fetch was the *metadata* JSON — a 200 that is not the artifact), local `sha256sum` matches.
- §5 verify-with-the-matching-verifier: `cosign verify-blob --bundle gpn-windows.zip.bundle …` ⇒
  **`Verified OK`** (linux half was already `Verified OK`). Both halves green.
- §6 strings scan, windows: `WEDGED: no output for` ⇒ 1, `silent for` ⇒ 1, test-only assert ⇒ 0.
- §6 `--version`: uploaded the two release exes to box 1 with `scp` over the userspace SOCKS proxy
  (41 s for 85 MB, no runner dispatch, temp copies deleted) ⇒ `gpn-node.exe 0.3.90` and
  `gpn_node 0.3.90 (spec 55, 6ad5e50c…)`. Both platforms agree with the crate version.

**§7 cut: attempted 23:52 PT, refused (not failed).** `release-cut.sh --version 0.3.90` downloaded and
sha256-matched both assets, then the CI-verification gate stopped it: `ABORT: no CI run for 6ad5e50;
its nearest verified ancestor d6c0e7b is 'in_progress:None' -- refusing to sign an unverified build`.
Correct behaviour — `6ad5e50c` is docs-only; the verifying CI run `46827711985` is still building.
Next run: re-run the same command once that run is `success`. No code change needed.

**Next first unticked box:** §5 second-miner re-proof (row 321) — needs 0.3.90 deployed (after §9).

## 23:47 PT (07:47Z) — 0.3.90 §0e re-measured (venue still absent), §5 five of eight boxes landed; Linux artifact published, verified, scanned

**A0 (CI):** `origin/main` HEAD `89dd01c7` is docs-only (checklist + loop log) ⇒ no `ci.yml` run for
the full 40-char sha, as designed (`paths-ignore`). Nothing waited on.

**§0e (stranger gate) — DONE 3/3, box 1 blocked-venue.** Venue re-measured over SSH this run:
`scripts/box4.sh 'Write-Output BOXFOUR'` ⇒ `box4: unreachable over the tailnet (ssh rc=255) after 2
attempt(s)` + `nc: … SOCKSv5 error: General SOCKS server failure` (exit 3 — proxy path checked, box 4
is powered off); `scripts/box3.sh 'Get-Process gpn_node,gpn-node'` ⇒ live pids 7024/4816 (a running
node, not wipeable); box 1 is the single-slot release runner and was busy with run 46830791844.
`test-lifecycle-fail-actions.py` ⇒ `PASS: 16 Fail call site(s) all name a cause and an action to take`
(exit 0, tree `89dd01c7`). Item 256 stays AWAITING-OWNER, 10th carry.

**§5 — Linux build finished and verified.** Run `46830788332` (linux) **completed success**;
`gpn-linux.tar.gz` 354,283,864 B published 07:28:46Z, API digest `sha256:b7211a89ce79563d5adfcc7cfef14a2a6b46912c74d16451212ff7490dcdbc29`
== local `sha256sum`. Extracted binaries: `gpn-node 0.3.90` and `gpn_node 0.3.90 (spec 55,
6ad5e50c3d27…)` — the build sha is this release's sha. `cosign verify-blob` against the published
`.bundle` ⇒ **Verified OK** (repo is private, so the keyless/cosign path is the correct one; the
workflow's `Provenance gate` step has no `if:` and sits at line 781, before publish at 809).

**§6 string scan (Linux half).** `strings -a gpn_node | grep -c 'WEDGED: no output for'` ⇒ 1, `'silent for'`
⇒ 1 (row 336 shipped). The single added literal in `service.rs` is the *test-only* assert message
`ours={ours} theirs={theirs} base={base}` (service.rs:4440, `#[cfg(test)]` from 4393) and is correctly
absent from the release `gpn-node` (`grep -c` ⇒ 0).

**§5 Windows** run `46830791844` still `in_progress` at 07:47Z — steps 1–10 green (`encoding guard`
passed, `build agent` succeeded), step 11 `build node` running on DESKTOP-USBUADL. Not waited on:
this run ends with the box carrying the run id.

**Per-item Windows evidence over SSH:** `(Get-Process gpn-node).Path` ⇒
`C:\gpn\data\update\current\gpn-node.exe`, `--version` ⇒ `gpn-node.exe 0.3.89`; providers and
supervisor live (gpn-node 71768, gpn_node 10788); no `secondary-status.json` under `C:\gpn`.
Exactly two runner dispatches exist for this release and both are the release builds — no per-item
dispatch. Row 321's second-miner re-proof needs the 0.3.90 deploy, so that box stays open for §10.

**Ticked:** §0e (3/3), §5 per-item-SSH, §5 same-SHA, §5 attestation-ordering (visibility + step
order), plus note-only updates on the Linux/windows build boxes and the artefact boxes.
Checklist now **30/62**; §5 at 5/8.

No `[TRIAGE]` item; no decision outstanding.

## 23:17 PT (07:17Z) — 0.3.90: §1–§4 plus all five item boxes ticked; both release builds dispatched

**A0 (CI):** `origin/main` HEAD `6ad5e50c` is docs-only (loop log + checklist) ⇒ `total_count: 0`
for the full 40-char sha, as designed. The code SHA `d6c0e7b9`'s run `46827711985` was still
`pending`; its predecessor `46820951327` (`ca9e4ba8`) had been `in_progress` **94 min** with the
Windows build job holding the single slot, so it was cancelled at 07:12Z — §5 is a build box and
the release dispatch was queued behind it.

**Verification on `6ad5e50c`:** `gpn-agent --lib` **911 passed / 0 failed / 14 ignored**;
`--bin gpn_node` 48 passed; `gpn-node --bin gpn-node` **314 passed / 2 ignored**; targeted
`secondary::` 46, `seal_watch` 9/9, `fork_choice` 15/15, `--test launcher_bootnodes` 4/4,
`test_versioning.py` 36 OK, `check-block-cadence.py --self-test` 10/10 (incl.
`twox128(System)=26aa394eea5630e07c48ae0c9558cef7`). `cargo fmt --all -- --check` clean and clippy
`--release --all-targets` with ci.yml's own `CLIPPY_ALLOWS` + `-D warnings` clean in both
workspaces.

**Ticked:** §1 Test first (3/3), §2 Implement (6/6), §3b items 332–336 (5/5, each with its commit
sha and test evidence), §3 Bump and record (4/4), §4 Push (4/4). Checklist now **24/62**.

**Dispatched, not waited:** `release-linux-selfhosted` **46830788332** and `release-windows`
**46830791844**, both on `6ad5e50c` at 07:12 PT. Next run reads their conclusions, then §5's
remaining boxes (per-item Windows SSH evidence, second-miner live state, attestation + verify)
and §6.

No `[TRIAGE]` item; no decision outstanding.

## 22:55 PT (06:55Z) — opened 0.3.90 and bundled the batch of five (rows 332–336)

**A0 (CI):** `origin/main` HEAD `0b35bf9f` is a loop-log/GPN-LIST docs commit ⇒ **no `ci.yml`
run exists for it** (`paths-ignore`, as designed). In flight and **not waited on**:
`46826247842` (`dc96c68b`, row 336) `pending`, `46820951327` (`ca9e4ba8`) `in_progress`. The one
red run in the window, `46813525887` (`76f14f31`), was the `rustfmt (check, agent)` step and is
already fixed by `ca9e4ba8` — verified by its own commit message and by the rows that cite it.

**Release state: no open checklist ⇒ section C ran.** 0.3.89 published + archived; the snapshot
showed five ready fixes (332, 333, 334, 335, 336), each already carrying its own fails-before /
passes-after proof. Batch policy (owner, 2026-11-25) is satisfied at exactly five, and none is
critical (no connect/AI rule), so this is the batch.

**Done this run:**
- `scripts/bump-version.py patch` ⇒ 0.3.89 → **0.3.90** across 15 manifests + 14 lockfile entries
  + `network.json`; `bump-version.py --check` ⇒ `lockstep: 15 manifest(s) and 14 lockfile
  entr(ies) agree`, `gpn version: 0.3.90`.
- CHANGELOG section written for 0.3.90 — no `_TODO_`; the five fixes described as a user sees
  them (silence watchdog, measured sealer rate, shared-work-base fork choice, real `twox128`,
  disabled-config validation, dated supervisor stamps).
- `scripts/make-release-checklist.py 0.3.90` ⇒ `docs/releases/0.3.90.md` (5 in-progress inserted
  at §3b, 5 blocked carried: rows 256, 295 and the older owner-gated ones).
- Rows 332–336 annotated `BUNDLED 0.3.90 (2026-12-02)`.
- One commit, one push: `d6c0e7b9` → `origin/main`.

**Generator warning, noted not panicked:** `unrecognised status tokens: ['DONE']` — one list row
(314) is spelled `DONE` rather than `COMPLETE`, so the generator neither bundles nor blocks it.
It is not in this batch either way; worth normalising when 314 is next touched so the tally is
not silently short.

**Next run:** work `docs/releases/0.3.90.md` box 1 (§3b row 332 is already code-complete — its box
is the artifact proof, so the first real work is §1/§2 build + test, then the Windows/Linux cut).
No `[TRIAGE]` item; no decision outstanding.

## 23:05 PT (07:05Z) — row 336 fixed: a wedged node now says so instead of going silent

**A0 (CI):** `origin/main` `a4ee616c` is a loop-log/GPN-LIST docs commit ⇒ **no `ci.yml` run
exists for it** (`paths-ignore` as designed). In flight and **not waited on**: `46820951327`
(`ca9e4ba8`, the rustfmt fix for the row-332 tests) still `pending`, `46813525887` (`76f14f31`)
`in_progress` 1 h 31 m on the single-slot runner. Neither is a build/publish box, so per the rule
neither is cancelled.

**Release state:** 0.3.89 published + archived, no open checklist. Batch rule: 332/333/334/335
were 4 ready fixes; **row 336 is now the 5th** ⇒ the next run opens 0.3.90 and bundles all five.
Nothing opened this run.

**Box worked — row 336 (NEW → IN-PROGRESS, fixed on `dc96c68b`).** The 8-minute silent freeze on
box 1 is an **in-process stall**, and I ruled out the three explanations that would have made it
unfixable from here:
- **not sleep**: `Power-Troubleshooter` has one resume on 2026-12-01 (10:26:31) and
  `LastBootUpTime` is 2026-11-10 — nothing at 19:43–19:51;
- **not Defender**: `AntivirusEnabled=False`, `ExclusionPath` empty;
- **not the supervisor**: its status printer wrote `children=6 node=up(pid 71768) … best=?` at
  both edges of the gap — process up, RPC gone.
What the log shows instead: 486 s of total child silence (`[zzz] Idle … best: #398975` 19:43:14 →
19:51:20), the child's own proposer measuring it (`[blk] Prepared block for proposing at 398973
(546098 ms)`), then one `Timeout while trying to acquire a write lock for the shared trie cache`
(upstream `sp-trie 26.0.0`, a 100 ms `try_write_for` — a symptom, not the cause).

**The fix is the part that was ours:** `spawn_stall_watchdog` treats an unanswered RPC as
"starting/restarting" and resets its clock, so a wedge is indistinguishable from a slow start and
was logged as nothing for 8 minutes. New `spawn_silence_watchdog` + `NodeSilence` output clock:
process up + had a working RPC + silent >60 s ⇒ `WEDGED: no output for Ns and the RPC on :P does
not answer … Last line: <the child's own last line>`, repeated every 5 min so a long freeze shows
its length. Silent-but-answering gets one milder line; a child that never answered RPC stays quiet
(the updater owns the first-start window). Also fixed the stamp that cost this run time:
`log_event` printed a bare UTC `HH:MM:SS` while child lines carry a local date — `[supervisor
03:51:20]` sat between `2026-12-01 19:51:20` lines, so the supervisor looked 8 h off. It now
prints `YYYY-MM-DD HH:MM:SSZ`.

**Evidence:** 3 new tests (known-answer date conversion incl. leap day; the verdict matrix with the
486 s case, the silent-but-answering case and the never-had-RPC start; the output clock);
`cargo test --release --bin gpn_node` ⇒ **48 passed / 0 failed**; `cargo clippy --release
--all-targets` with CI's `CLIPPY_ALLOWS` + `-D warnings` ⇒ **clean**; `cargo fmt --all -- --check`
⇒ clean. Live proof (the WEDGED line on a real box-1 freeze) needs the 0.3.90 binary — the row
stays IN-PROGRESS until then.

**Still unattributed:** what stalls the node's threads for 8 minutes. Next step when it recurs on
0.3.90: the WEDGED line will carry the child's last line, and a `RUST_LOG=substrate_service=debug`
start on box 1 should name the holder. No `[TRIAGE]` item; no decision outstanding.

## 22:13 PT (06:13Z) — row 333's "shared pause" attributed: the peer froze for 8 min, holding the trie-cache lock

**A0 (CI):** `origin/main` HEAD `850e2a41` is a loop-log docs commit ⇒ no `ci.yml` run for it
(`paths-ignore` as designed; the only check on the sha is Cloudflare `Workers Builds` = success).
Run `46820951327` (`ca9e4ba8`, the rustfmt fix) was still `pending` and `46813525887` still
`in_progress` at the start of this run: noted, **not waited on** — CI is in flight most of the time
on a single-slot runner and blocking on it is the stall the rule forbids.

**Release state:** 0.3.89 published + archived, no open checklist, **4 ready fixes** (332, 333
parts 1–2, 334, 335), one short of the batch of five ⇒ no version opened, nothing manufactured to
reach five.

**Verified the queued fixes are green on HEAD rather than trusting their commit messages:**
- row 332: `cargo test --release -p gpn-agent --lib -- a_present_card_is_validated_even_when_disabled`
  ⇒ **1 passed**.
- row 334: `cargo test --release -p gpn-node --bin gpn-node -- fork_choice` ⇒ **15 passed**; the
  three `service::work_window_tests` ⇒ **3 passed** (`a_per_tip_window_inverts_when_difficulty_is_easing`,
  `a_shared_base_never_prefers_the_shorter_branch`, `the_base_is_the_shorter_tips_window`).
- row 335: all five scripts now hash correctly — `twox128(b"System")` ⇒
  `26aa394eea5630e07c48ae0c9558cef7` in `retarget-steps.py`, `retarget-sim.py`,
  `block-time-sampler.py`, `soak-record.py`, `check-block-cadence.py` (5/5 OK).

**Box worked — row 333, the "shared pause": attributed, and it is not this node.**
- Scanned 1,300 blocks (398265..399564) with the now-correct timestamp read: exactly **one gap
  >120 s, 163.6 s, #398988 19:45:35 → #398989 19:48:19**. No `Reorg` anywhere near it (19:41:29
  was #398971/72, 21:20:47 was later) — so unlike the 405.84 s gap (row 334's backwards reorg),
  this one is *not* a reorg artefact.
- This node searched the whole 164 s at a steady rate: `sealer: still searching template
  0x2a4f68d7… after 164.2s (980 nonce window(s) searched, GPU healthy, submit not yet attempted)`
  ⇒ 5.98 windows/s = **6.3 Mhash/s**, no park line, no error.
- **Box 1 went silent.** Its log has no line at all between `2026-12-01 19:43:14 [zzz] Idle
  (1 peers), best: #398975` and `19:51:20 conn: connected peers = 0` — 8 min 6 s with no 5 s Idle
  beats either, so the whole runtime stopped, not just the sealer. First line after it:
  `19:51:23 Timeout while trying to acquire a write lock for the shared trie cache`, then
  `[blk] Prepared block for proposing at 398973 (546098 ms)`. Same pair at `11:29:04`.
- **Why that makes a 164 s gap:** box 1 hashes 21.6 windows/s (1732 windows / 80.1 s) against this
  node's 6.0 — it is ~78 % of the fleet. Frozen, the fleet mean goes from 16 s to ~80 s, so 163.6 s
  is **2.0× the remaining fleet's mean**, not 10×. The row's "10× the mean" alarm was being computed
  against a mean the fleet could not hold while its fastest miner was dead.
- Filed **row 336** (node freezes silently for 8 min, trie-cache write-lock timeout on recovery,
  546 s proposer stall) with a measurable done-when: no silent window >60 s, a WARN naming the lock,
  and the 546 s prepare gone or attributable.

Batch count after this run: 4 ready fixes + row 336 as NEW work (not a fix yet) ⇒ still no release.
No `[TRIAGE]` item; no decision outstanding.

## 21:57 PT (05:57Z) — the sealer's nonce counter is honest; a red fmt step on main fixed

**A0 (CI):** HEAD `23a66d99` had one run, `46817905083` — and the runs list showed something no
summary had mentioned: **every push run since 05:11 is `cancelled` with 0 jobs**. The cause is the
single-slot runner plus GitHub's own concurrency rule: a newly *queued* run cancels a previously
*pending* run in the same group (not `cancel-in-progress`, which ci.yml only sets for PRs). So each
push supersedes the last. Then `46813525887` (`76f14f31`, still running the Windows job on box 1)
turned out to carry a real failure: job `fmt + clippy`, step **`rustfmt (check, agent)` FAILED**
at 05:04:15. Cause: the row-332 fix (03:5xZ) added tests that were never rustfmt'd. Proof on the
tree: `cd gpn-agent && cargo fmt -- --check` printed three diffs (`gui.rs:1306`, `gui.rs:1315`,
`secondary.rs:2103`); after `cargo fmt`, both crates read clean. Fixed in `ca9e4ba8`, run
**46820951327** queued. That was this run's A0 box.

**Release state:** 0.3.89 published + archived; no open checklist. Batch rule ⇒ **4 ready fixes
(332, 333, 334, 335)**, one short of five ⇒ no version opened.

**Box worked — row 333 part 2, "the 13.7× search itself": the premise was arithmetic, not a bug.**
- **The counter reconciles with the blocks we win.** 14,076 sealer beats since 2026-11-25
  (10,097 templates, mean 165.5 windows) ⇒ **1.752e12 nonces searched**; 6-day mean target
  4.82e8 attempts/block (87 samples through row 335's fixed `twox128` key) ⇒ **3,636 expected
  wins vs 3,995 blocks actually authored** by our account (`f063394e…`, pinned by matching the
  21:38:05 `slow solve` to block #399413 ts 05:38:05Z; 25.6 % of the last 15,600 blocks).
  9 % agreement ⇒ row 333's hypothesis (b) ("windows cover fewer nonces than counted") is refuted
  at the only level that matters: the observed block count.
- **The 220.8 s search is a 3.1× tail.** At that window's difficulty (5.416e8 attempts) one miner
  at 7.67 Mhash/s expects **70.6 s**, so 220.8 s = **3.13×, p = 0.044** — the row's 13.7× came
  from dividing by the *fleet* mean block interval (16 s), which is the wrong denominator for a
  single miner. Same correction as the 163.62 s gap (3.0×, p≈5 %).
- **Code:** `SealWatch::solved` now takes the template's target and prints the multiple against
  this sealer's measured rate — `took 62.2s to find a nonce (3.1x the 20.1s this target expects
  at 7.67 Mhash/s measured)` — and omits it rather than invent one. `cargo test --release
  -p gpn-node --bin gpn-node -- slow_solve seal_watch` ⇒ **9 passed / 0 failed**, `cargo fmt
  --check` clean, `cargo clippy --release --all-targets` with CI's allow-list ⇒ no warnings.
  Commit `c9dd0dac`.

**Still open on 333:** the *shared* pause (all miners silent together), which is not this miner's
arithmetic; the cadence gate's clause 3 is its detector and the 05:32Z run reads PASS (max gap
87.8 s, tail 2 vs 0.67 expected, p 0.144). No `[TRIAGE]` item this run.

## 21:35 PT (05:35Z) — the cadence gate was testing a property a healthy chain cannot hold (row 333 part 3)

**A0 (CI):** `origin/main` HEAD `1e3b8b97` is a docs commit (row 335 + loop log) ⇒ `total_count 0`
runs for it, `paths-ignore` as designed. Nothing to wait on.

**Release state:** 0.3.89 published + archived, no open checklist, no `NEW` rows. Batch rule ⇒
**4 ready fixes (332, 333 part 1, 334, 335)**, one short of five, so no version was opened and no
row was invented to reach five.

**Box worked — row 333 part 2/3, the fleet-correlation question, measured instead of guessed:**
- **Only three miners exist, at roughly equal share** — read the author out of each block's
  `PreRuntime`/`pow_` digest: 398944..399043 ⇒ 38/32/30 blocks; 396946..397045 ⇒ 59/23/18. "All
  miners silent together" is three miners, and hypothesis (c) ("one fast miner carries the mean")
  is refuted — no author exceeds 59 %.
- **Difficulty is flat through the 163.62 s gap** (`GPUPoW::Difficulty` = `9.314823e+29` at every
  block 398975..398999) ⇒ retarget overshoot is not the mechanism there.
- **The gap distribution is exponential to within 1 % out to 10×**: 4,892 gaps on 2026-12-01, mean
  15.81 s, median 11.00 s (0.696 vs 0.693) — 204 gaps in 3–5× (211 predicted), 36 in 5–10× (33).
  Only ≥10× has excess: **3 observed vs 0.22 expected**, and one of those is row 334's reorg.
- **Therefore the row's own acceptance test was wrong.** "No gap exceeds 10× the mean" fails by
  pure sampling ~1 day in 4.6 on a healthy chain (e^-10 per gap × 99 gaps × 48 windows/day). A gate
  that cries wolf 1 day in 5 stops being an alarm — the row-271/319 class in reverse.

**Fix shipped to `main` (not released; rides the next batch):** `check-block-cadence.py` clause 1 is
now sample-size aware — `--max-ratio auto` (default) = `-ln(FA_TARGET/n)` ⇒ **11.50× at 99 gaps**,
printing its own false-alarm budget — and a **new clause 3** is the correlation detector: count gaps
>5× the mean and fail only when the count is improbable for a memoryless aggregate (`p < 1e-3`).
That is the only test that can see a *herd* stall, where no single gap is extreme.
`cadence-gate-watch.sh` now writes `tail_fail`/`tail_observed`/`tail_expected`/`tail_p` to state.

**Evidence:** self-test **10/10** (was 8) — cases 9/10/11 added (9.7× is not clause 1 at 99 gaps;
a herd window with 9 × >5× and zero clause-1 violations ⇒ `tail_fail`; an exponential window ⇒ no
tail failure). Real windows: 19:45–20:01 (10.18×) OLD FAIL → NEW PASS with clause 3 p = 0.144; 11:31
(17.56×) **still FAIL** under both, so the genuine anomaly keeps its alarm. Live call site re-run:
exit 0, `~/.gpn/cadence-gate.state` ⇒ `tail_observed 2 / expected 0.67 / p 0.144`.

**Queue afterwards:** 332, 333, 334, 335 ready ⇒ 4/5; 256/295 AWAITING-OWNER; owner decisions
elsewhere unchanged. No `[TRIAGE]` item this run.

## 21:20 PT (05:20Z) — our own evidence scripts could not read chain storage: twox128 was wrong (row 335)

**A0 (CI):** `origin/main` HEAD `a4aff586` is a docs commit (row 334 + loop log) ⇒ no run for it,
`paths-ignore` as designed. The code commit behind it, `a783b72e` (row 334), has run
**46813525887** in progress — noted, not waited on.

**Release state:** 0.3.89 published + archived, no open checklist, node answers `system_version`
⇒ 0.3.89. Batch rule ⇒ **3 ready fixes (332, 333 part 1, 334)** + this run's make **4** — still
short of five, so no version was opened.

**Box worked — row 333's third instance, then the defect that made the measurement impossible:**
- The 163.62 s gap (gate window 398944..399043) is a **genuine no-block-authored window**, not a
  submit failure: `#398988` ts 19:45:35 → `#398989` ts 19:48:19, this node on template `0x2a4f68`
  for the whole 164.2 s, `140 nonce window(s)` at 23.8 s → **980 windows = 1.03e9 nonces** at the
  end, then imports a peer's `#398988` and seals `#398989` itself 2 s later. Rate through it
  **5.97 w/s** vs the healthy 7.31 (the 19:47–19:48 droop band — real, but only ~1.2× of the gap).
- On-chain target measured (for the first time): `GPUPoW::Difficulty` at #398987 =
  **3.4083406460e77** ⇒ 3.397e8 attempts ≈ 324 windows mean ≈ 44 s solo ⇒ the stall was **3.0× the
  mean, p ≈ 5 %**. An ordinary tail for one node — but the peers sat on `best=#398987` too, so the
  open question is what silences the *fleet* together. Part 2 stays open with that restated.
- **Found and fixed the reason that number had never been read: `twox128` was wrong in five of our
  own scripts.** `_xxh64(data, seed=0)` never used `seed` and started from `len(data)`, so
  `twox128` returned one digest twice — `twox128(b"System")` ⇒ `9cc1f8093d697db5 9cc1f8093d697db5`
  instead of `26aa394eea5630e07c48ae0c9558cef7`. Every `state_getStorage` key was therefore wrong,
  every read returned null, and on 2026-11-20 that null was written into the cadence gate as
  "*`state_getStorage` returned None for every block on spec 52*". It was our hash, not the runtime.
  Fixed in `check-block-cadence.py`, `block-time-sampler.py`, `retarget-sim.py`,
  `retarget-steps.py`, `soak-record.py`; self-test case 8 asserts both vectors (8/8 PASS); live
  read works and `retarget-steps.py --blocks 120` now emits a real table (3 retarget events,
  mean |step| 4.5 %, max +9.0 %) where it previously had no difficulty data at all. Row 335.

**Queue afterwards:** 332, 333 (part 1), 334, 335 ready ⇒ 4/5; 256/295 AWAITING-OWNER; 5 BLOCKED
(12/13/17/26/153, all owner decisions). No `[TRIAGE]` item this run.

## 20:58 PT (04:58Z) — row 333 mechanism FOUND: the 405 s gap was a backwards reorg (fork-choice work window)

**A0 (CI):** HEAD `1d2748e6` (docs: row 333 + loop log) is covered by run `46811041492`, **pending** — noted, not waited on.
The code commit behind it, `188d669d` (sealer heartbeat), is what that run actually builds.

**Release state:** 0.3.89 published + archived, no open checklist. Batch rule ⇒ 2 fixes ready (332, 334), 3 short. No version opened.

**Box worked — row 333 part 2 (the 13.7× search, mechanism open):**
- Nonce-rate measurement from the production journal (1810 beats / 4835 blocks / 1179 mined = 24.4 % share): rate is **flat at 7.31 windows/s** (p25 = p75 = 7.31), including 7.30/s through the 220.8 s / 1611-window stall ⇒ coverage hypothesis (b) **refuted**.
- The 405.8 s gap itself is a **fork-choice defect, new row 334**: at 11:27:04 the node imported the 405 s-stale branch tip and `Reorg on #397038 → #397033`, five blocks BACKWARDS, because `chain_work`/`branch_work_from_parent` summed a fixed 512-block count ending at each tip — with difficulty easing the longer branch sums lower. Chain timestamps confirm the winning branch: `#397033` 11:20:19.156 → `#397034` 11:27:04.991.
- **Fixed on `main` (`a783b72e`)**: `common_work_base = min(tip) − WORK_WINDOW`, both branches measured from it; log now prints `work base #N`. Tests: inversion reproduced by the old formula + new formula cannot prefer the shorter branch; `-- fork_choice service::` 47 passed / 0 failed; fmt clean; clippy no new findings in `service.rs`.
- Side observation for a future row: 19:47–19:48 shows 5.5–6.0 windows/s (a 20 % GPU slowdown, likely AI contention).

**Next run:** first unticked box when a version opens; batch needs 3 more ready fixes.
## 20:35 PT (04:35Z) — the cadence gate has been FAILing all day; filed row 333, fixed the dishonest heartbeat line

**A0 (CI):** `origin/main@5e12800a` is a docs commit (soak close) ⇒ no run for it, `paths-ignore` as designed.
The code commit behind it, `654fabb2` (row 332), still has run `46805702503` **pending** behind a busy Windows
runner (`DESKTOP-USBUADL busy=true`) — noted, not waited on.

**Release state:** 0.3.89 published, checklist archived with 0 unticked boxes, node answers `system_version`
⇒ `0.3.89`, `releases.json` serves it. No open release; batch rule ⇒ **1 fix ready (332), 4 short of a cut**,
so this run collected evidence rather than inventing a version.

**Box worked — the cadence gate (row 217/218 acceptance), which is red and nobody had read:**
- `journalctl --user -u gpn-cadence-gate` ⇒ FAIL ×3 today: `max gap 162.97 s` (01:31), `405.84 s` (11:31,
  window 396946..397045, mean 23.11 s = 17.56x) and `163.62 s` (20:01, 10.18x).
- The 405 s gap is real chain time: my own `chain_getBlock` reads ⇒ `#397033` ts 11:20:19.156 PT,
  `#397034` ts 11:27:04.991 PT (+405.8 s), monotonic, and the chain otherwise tracks wall clock (head
  ts 20:30:07 vs wall 20:30:19). Inside it this node logged eleven sealer beats on one template, 20.1 s → 220.8 s,
  **1611 nonce windows**, no park line, no error — then `Imported #397035` at 11:25:01.
- Arithmetic: 1611 × `GPU_BATCH` (1<<20) = 1.69e9 nonces vs ~117 windows expected for a seal at a 16 s mean ⇒
  **≈13.7× the expected search, p ≈ 1.1e-6**. Nonce-space skipping is ruled out (`gpu_miner/mod.rs` launches
  `round_up(batch,256)`, counter advances by `batch`). Not arrival noise, not coverage: mechanism open.
- Fixed the part that is fixable now: the heartbeat's `GPU healthy` was a **literal** — it printed identically
  during a 220 s stall and during healthy mining. It now reports the rate it actually measured
  (`7.3 Mhash/s measured over the last 20.1s`) and names a beat that got nothing back
  (`NO batch returned in the last 20.1s — the GPU is not completing work`). Fails-before/passes-after proven:
  the two new tests panic on the pre-fix tree quoting the old line; after, `cargo test --release -p gpn-node
  --bin gpn-node seal_watch` ⇒ 7 passed, fmt clean, clippy with ci.yml's own allow-list ⇒ no warnings.
- Filed **row 333** (IN-PROGRESS, part 2 open) with all of the above plus the three hypotheses and the cheapest
  next measurement.

**Queue afterwards:** 332 ready (1/5), 333 needs work (not a batch candidate), 256/295 AWAITING-OWNER,
5 BLOCKED (12/13/17/26/153 — all owner decisions). No `[TRIAGE]` item this run.

## 20:10 PT (04:10Z) — row 273 CLOSED: seven-day soak GREEN on day 8

**Box worked: row 273 (seven-day soak) — the only workable IN-PROGRESS row; 332 already fixed and waiting for a 5-item batch.**

- A0: HEAD `77f69211` is a docs commit (loop log) ⇒ no run for it; the code commit behind it `654fabb2`
  (row 332 fix) has CI run `46805702503` **queued** — noted, not waited on.
- `scripts/soak-record.py` ⇒ `recorded day 8 at height 399064` (day 7's record was 5.6 h short of 7 d of wall time).
  Day-8 numbers: effective **15.58 s/block** over 2265 blocks / 9.80 h vs the 13.4 s baseline (drift, named),
  authored p50 **10.94 s** / p95 46.81 s, peers 2 (journal min 1 / max 2, **0 lines at 0 peers**), 3759 imports,
  longest import gap 227 s, 1 termination / **0 unexplained**, 0 `Reason:`/ban lines, gate-6 strings all 0,
  jobs 223/256 succeeded, updater `confirmed 0.3.89 is running`, box 1 peers=1 height=399065.
- `--verdict --write-verdict` ⇒ **SOAK GREEN**: 8 sections spanning 2026-11-25 23:57 → 2026-12-02 04:09 UTC
  (7 d 4.2 h). test 2 PASS (7 versions 0.3.81–0.3.89 confirmed), test 3 PASS, test 6 PASS; tests 1/4/5
  NOT-COVERED by a soak by construction (recorded as such, not counted as passes).
- Drift named, not hidden: peers 3→2 (−33.3 %), p50 8.39→10.94 s (+30.4 %) week over week; the p50 move is the
  PoW seal-time tail already attributed in the 2026-11-26 note, not a stall (0 unexplained gaps).
- Row 273 → **COMPLETE** in `GPN-LIST.md` with the evidence inline; `docs/releases/INDEX.md` 0.3.89 row amended.
- Queue afterwards: 332 fixed on main awaiting the five-fix batch (1/5 ready); 12/13/17/26 BLOCKED, 256/295
  AWAITING-OWNER, 314 DONE-but-unreleased.

## 19:48 PT (03:48Z) — row 332 fixed on main (disabled second-coin config now validates its cards); soak day 7 recorded, gate 5.6 h short

**A0 (CI):** no check-runs exist for `origin/main@6b16b116` — docs-only commit, `paths-ignore` working as
designed. Nothing to act on.

**Release state:** 0.3.89 published (`releases.json` `published_at 2026-12-02T01:57:09Z`) and the running
node answers `system_version` ⇒ `0.3.89`; `docs/releases/archive/0.3.89.md` has 0 unticked boxes. No open
release → nothing to bundle yet (batch rule: 1 ready fix, needs 5).

**Box worked — row 332 (code + test):**
- Cause, read in the code: `SecondaryState::validate` (`gpn-agent/src/secondary.rs:367`) returned `Ok(())`
  on its first line when `!self.enabled`, so the endpoint's `state.validate()` (`gui.rs:581`) never looked
  at a card unless mining was switched on.
- Fix: `enabled` now decides **one** rule only — whether "no card configured" is an error. A card that is
  present is validated whether or not the feature is on, and `write_state_at` (which also validates)
  enforces the same rule on the disk path.
- Proof (fails before, passes after): with the pre-fix `validate` restored the two new tests FAILED —
  `a disabled invalid card must be refused: {"ok":true,…"address":"9fSgJ7Bm-xUxBQJ454"…}` (the invalid
  address was normalised and written) — and with the fix they pass:
  `cargo test --lib -- a_present_card_is_validated_even_when_disabled second_coin_can_be_enabled
  enabling_with_no_card` ⇒ **3 passed, 0 failed**. Full suite `cargo test --lib` ⇒ **911 passed, 0 failed,
  14 ignored**. Clippy: 0 findings in `secondary.rs`/`gui.rs` (the 35 `-D warnings` errors this host's
  rustc 1.98.1 raises are pre-existing in other modules, none in the files touched).
- Row 332 marked IN-PROGRESS with the sha; it rides the next bundle.

**CI handle:** push `654fabb2` started `CI` run **46805702503** (run_number 1147). Not waited on — next run reads its conclusion.

**Row 273 (seven-day soak, IN-PROGRESS):** day 7 was already recorded (2026-12-01 18:20 UTC, height
396799). Verdict regenerated then is honest and unchanged: gate **NOT MET YET** — test 2 PASS (6 distinct
versions confirmed by the updater: 0.3.81/83/85/86/87/88), tests 3 and 6 INCOMPLETE because the seven day
sections span 6 d 18.4 h of wall time (5.6 h short; the soak started 23:39Z on 2026-11-25, so full 7 days
lands 2026-12-02 23:39Z), tests 1/4/5 NOT-COVERED with the pointers to where their evidence lives. Nothing
to do but let the timer run; the record which crosses seven days is the 2026-12-03 17:09 UTC pass.

## 03:45Z (19:45 PT) — 0.3.89 §9/§10/§10b ticked, release FILED to archive (12/12 remaining boxes)

**Boxes worked: §9 (4/4), §10 (3/3), §10b (2/2), §0b filing (2/2).**

- §9: both nodes self-updated unattended — Linux `gpn-update.service` 18:11:33 PT start → units stopped
  18:12:38 → fleet re-exec `version 0.3.89` 18:12:46 → `confirmed 0.3.89 is running` 18:13:04;
  `update-attempts.json` record `{0.3.89, confirmed, attempts 1, release_id 91e2c631…}`. Box 1
  `C:\gpn\update.log`: 18:30:08 `update available: 0.3.89` → 18:31:09 `GPN-Node stopped (forced)` →
  18:31:25 `downloading 0.3.89 (264.1 MB)` → `current -> versions/0.3.89 previous: 0.3.88` →
  18:33:47 `CONFIRMED … after 139 s`. Rollback versions retained on both (0.3.88 + 0.3.89).
- §10 box 1: row 328 proven live on box 1's 0.3.89 — `pool:"notapool"` ⇒ 400 naming
  `de.ergo.herominers.com:1180 (herominers), pool.woolypooly.com:3100 (woolypooly)`; `herominers` stored as
  the url; `-` in an address still refused as non-base58.
- §10 box 2: local node held the same 2 peer IDs 5 m 23 s apart (03:31:02Z → 03:36:25Z), 0 `Reason:` /
  `gpn-isolated` / `gpn-forked` in >24 h of journal, no markers on disk. Box 1's only 2 matches are from
  2026-11-30 11:42 (before this release).
- §10 box 3: GPN-LIST rows 326-331 → COMPLETE 0.3.89; row 273 (seven-day soak) left IN-PROGRESS.
- Filed: `docs/releases/archive/0.3.89.md` + INDEX row.

**New row filed (not fixed — release is closed):** 332 — `SecondaryState::validate` returns `Ok(())` when
`enabled:false`, so `POST :8099/api/secondary` stores an invalid address/pool on a disabled config
(measured: `9fSgJ7Bm-xUxBQJ454` accepted with `enabled:false`, 400 with `enabled:true`). Cannot mine while
disabled; the file just holds a value the API would refuse.

**Watch, not a blocker:** box 1 is on 1 peer (`12D3KooWAFtUNxc…hSVFo`) where 0.3.88's proof saw 3. It is
importing blocks (`Imported #398953`) and sealing, so not isolated — but lower than yesterday.

**Finding for the next release:** Linux `gpn_update --apply --quiet` emits no check/download/swap lines, so
the platform that updates unattended most often has the least log of what it did. Consider dropping
`--quiet` for a per-step line at least on apply.

## 19:22 PT — 0.3.89 §8 (verify as a stranger) boxes 1-4 ticked — `--verify-published` exit 0

**Box worked: §8 box 1 (`release-cut.sh --verify-published`) — and boxes 2-4 satisfied by the same run.**

- `scripts/release-cut.sh --verify-published --version 0.3.89` ⇒ **exit 0**, anonymous (no token, no
  cookie jar): linux 354,179,875 B `91e2c631…6aa03`, windows 264,063,682 B `4c1a571f…3d48a`, both
  "matches the manifest" ⇒ `PASS: both manifest assets are publicly downloadable by exact filename
  and match their sha256/size`. Also printed `canary proof: … proves 0.3.89 — the fleet may update`
  and `stranger check: …/releases.json serves version 0.3.89`.
- Box 4 needed a fix, not just a poll: `docs/downloads.md:3` still stamped **0.3.88**. Restamped to
  0.3.89 with this run's real numbers (2026-12-02 03:20Z, block 398,811 from `chain_getHeader`).
  Live polls: `https://gpncoin.ai/docs/downloads` ⇒ 200 serving `0.3.89`, `releases.json` ⇒ `0.3.89`,
  `website/download.html` ⇒ `Current signed release: 0.3.89`.
- A0: HEAD `120b85a1` is docs-only ⇒ `total_count: 0` runs (paths-ignore intact, expected).
- Next run: §9 box 1 (one node updates itself). Box 1's 18:30 unattended tick to 0.3.89 already
  provides that evidence (`CONFIRMED: 0.3.89 is running` at 18:33:47) — verify and tick, don't redo.


## 10:56 PT (18:56Z) — **attestation ordering proven (private repo ⇒ cosign); linux build published past the gate, windows still queued**

**A0 CI.** `reset --hard origin/main` ⇒ `15548ae7` (`docs/UPDATE-CHECKLIST.md` only) ⇒ docs-only, 0 runs
for that sha, expected. Run `46939156678` (code sha `2662cd84`) is still `pending` from 18:22Z; noted,
not waited on.

**Box ticked — §5 *attestation runs before publish*.** `GET /repos/jeremyzguo/gpn_coin` ⇒
`visibility: private, private: true` ⇒ cosign-bundle path, not GitHub-native. Observed in linux run
`46942318026`: step 8 (GitHub attest, public only) `skipped`, step 9 keyless cosign `success`, step 10
provenance gate `success`, step 12 publish `in_progress` — sign → gate → publish. `release-windows.yml:739-810`
gate has no `if:` and throws on missing/short bundle or failed `verify-blob`, before the publish step.

**Builds.**
- linux `46942318026`: compiled, packaged (354 MB tarball), cosign-signed, gate PASSED; still in the
  publish upload step when this run ended. Conclusion read next run.
- windows `46942354773`: still `queued` (box 1 single slot busy with CI `46935527255`).

**Why nothing else was boxed this run:** the first unticked box (row 321, second miner actually starts)
must run against the 0.3.91 install, i.e. after this release deploys — and mutating SSH on box 1 yields
while a release job is in flight. Artifact scan / `--version` / digest checks all need the two publishes.

No blockers, no [TRIAGE] items.

## 14:20 PT (22:20Z) — **windows CI stepped to a fresh link at 14:21, still the only gate; §7 cut still refuses**

**A0 CI.** HEAD after reset = `84084ba3` (docs/log commit) ⇒ `GET /actions/runs?head_sha=84084ba3…`
`total_count: 0`, expected under `paths-ignore`. Gating run unchanged: `46939156678` (sha `2662cd84`)
`in_progress`, `updated_at 20:06:26Z`. Jobs: secret-scan, fmt+clippy, linux (`143725671969`, all 34
steps) **success**; windows job `143724275317` step 8 `Build + test gpn-agent (release)` now 93 min
into the step (134 min on the job).

**Alive, measured:** `scripts/box1.sh "Get-Process cargo,rustc,link"` at 14:22 PT ⇒ cargo pid 11268
(since 13:09:15) with **fresh** `rustc` 32776/63792 and `link` 39064/52068 all started 14:21:06–14:21:11
PT. A new child every minute is forward motion, not a hung link, so it was not cancelled. The §7 gate
(`require_green_ci` → `ci_verdict_for`) only accepts `completed:success` for `2662cd84` or a docs-only
gap to a green ancestor; a `cancelled` verdict is refused, so cancelling here would destroy the one
run that can sign this release.

**Boxes ticked — 0.** First unticked box is still §7 `scripts/release-cut.sh --timeout 300`. All 28
unticked boxes are §7–§10b, i.e. downstream of the cut. No new work may be bundled while 0.3.91 is in
flight (§0).

**Handle carried:** re-run `scripts/release-cut.sh --version 0.3.91 --timeout 300` the moment
`GET /actions/runs/46939156678` ⇒ `completed success`; on `failure`, quote the failing step first.
