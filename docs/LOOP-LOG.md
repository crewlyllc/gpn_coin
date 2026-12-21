## 14:05 PT RELEASE LOOP — row 443 fix implemented in tree (1 NEW, 0 IN-PROGRESS; version still waits) — ENDED

A0: origin/main HEAD `bf179f12` (13:30 loop-log, docs-only) — only `Workers Builds: gpn-coin` (completed/success) on the SHA; latest Actions run on main: CI `5b998e69` → completed success (2026-12-21T14:49:47Z). Continue to A.

A/C: no release open (`~/.gpn/release-in-flight` absent; docs/releases holds only archive/, evidence/, INDEX.md, timing/); GPN-LIST: 0 IN-PROGRESS, 1 NEW (row 443). Five-or-critical threshold still not met (provider serving since live keystore restore), so no version started. Worked the NEW row in tree instead (not bundled, not a release): row 443 — `Sr25519Signer::drop_unauthorised_pq_key` + `reconcile_push_signer_pq_key` compare the local PQ keystore with on-chain `PqAccounts::AuthorisedKeys(account)` before the heartbeat push loop starts; mismatch ⇒ drop the PQ key, fall back to the sr25519 overlap (provider still serves), log `PQ KEYSTORE MISMATCH (row 443)`. Tests: `cargo test --lib pq_signature_tests` 5/5 green (new `a_keystore_key_that_is_not_authorised_falls_back_to_sr25519`); `cargo build --bin gpn_provider_status` ok. Row 443 stays `NEW` (unreleased; note added).

Release state: gpncoin.ai `releases.json` ⇒ `0.3.115`; local RPC `system_version` (:9944) ⇒ `0.3.115`.

No boxes ticked (no checklist open), no blockers, no [TRIAGE].

## 13:30 PT RELEASE LOOP — idle: no release in flight, 1 NEW (row 443), 0 IN-PROGRESS; batch waits — ENDED

A0: origin/main HEAD `818431cf` (13:10 loop-log, docs-only) — 0 Actions runs for this SHA (paths-ignore). Latest main run: CI `5b998e69` → completed success (2026-12-21T14:49:47Z). Continue to A.

A/C: no release open (`~/.gpn/release-in-flight` absent; docs/releases holds only archive/, evidence/, INDEX.md, timing/); GPN-LIST: 0 IN-PROGRESS, 1 NEW (row 443, PQ keystore ≠ AuthorisedKeys detection/recovery — incident fixed live on box 3, code fix pending); five-or-critical threshold not met and no critical cut applies (provider serving), so per the 2026-12-18 owner rule the next version waits. Working tree clean. AP re-checked: 4 providers, 4 healthy, 1 unreachable endpoint (row 443 recovery holding).

Release state: gpncoin.ai `releases.json` ⇒ `0.3.115` (published 2026-12-19T02:20:53Z); local RPC `system_version` (:9944) ⇒ `0.3.115`.

No boxes ticked, no blockers, no [TRIAGE].

## 13:10 PT RELEASE LOOP — idle: no release in flight, 1 NEW (row 443), 0 IN-PROGRESS; batch waits — ENDED

A0: origin/main HEAD `c0239181` (13:09 GPN-LIST row 443 event, docs-only) — 0 Actions runs for this SHA (paths-ignore). Latest main run: CI `5b998e69` → completed success (2026-12-21T14:49:47Z). Continue to A.

A/C: no release open (`~/.gpn/release-in-flight` absent; docs/releases holds only archive/, evidence/, INDEX.md, timing/); GPN-LIST: 0 IN-PROGRESS, 1 NEW (row 443, PQ keystore mismatch recovery — incident fixed live on box 3, code fix pending); five-or-critical threshold not met and no critical cut applies (provider is serving again), so per the 2026-12-18 owner rule the next version waits. Working tree clean.

Release state: gpncoin.ai `releases.json` ⇒ `0.3.115` (published 2026-12-19T02:20:53Z); local RPC `system_version` (:9944) ⇒ `0.3.115`.

No boxes ticked, no blockers, no [TRIAGE].

## 12:50 PT RELEASE LOOP — idle: no release in flight, 0 NEW, 0 IN-PROGRESS; nothing to bundle — ENDED

A0: origin/main HEAD `d973dd5f` (12:30 loop-log, docs-only) — 0 Actions runs for this SHA (paths-ignore). Latest main run: CI `5b998e69` → completed success (2026-12-21T14:49:47Z). Continue to A.

A/C: no release open (`~/.gpn/release-in-flight` absent; docs/releases holds only archive/, evidence/, INDEX.md, timing/); GPN-LIST: 0 IN-PROGRESS, 0 NEW; five-or-critical threshold not met; nothing to bundle. Working tree clean (no pools.json refresh since 12:30).

Release state: gpncoin.ai `releases.json` ⇒ `0.3.115` (published 2026-12-19T02:20:53Z); local RPC `system_version` (:9944) ⇒ `0.3.115`.

No boxes ticked, no blockers, no [TRIAGE].

## 12:30 PT RELEASE LOOP — idle: no release in flight, 0 NEW, 0 IN-PROGRESS; nothing to bundle (+ pools.json measurement refresh) — ENDED

A0: origin/main HEAD `400a5855` (12:10 loop-log, docs-only) — 0 Actions runs for this SHA (paths-ignore). Latest main run: CI `5b998e69` → completed success (2026-12-21T14:49:47Z). Continue to A.

A/C: no release open (`~/.gpn/release-in-flight` absent; docs/releases holds only INDEX.md); GPN-LIST: 0 IN-PROGRESS, 0 NEW; five-or-critical threshold not met; nothing to bundle. Local `docs/pools.json` refreshed at 20:21Z by the scheduled pool verifier — committed with this entry (docs-only).

Release state: gpncoin.ai `releases.json` ⇒ `0.3.115`; local RPC `system_version` (:9944) ⇒ `0.3.115`.

No boxes ticked, no blockers, no [TRIAGE].

