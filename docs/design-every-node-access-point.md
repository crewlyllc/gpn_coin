# Every node is an access point (owner, 2026-12-30)

> Jeremy: *"For gpn, I want to add another functionality. I want each node to be an access point."*
> and: *"And each user can connect to the network via their own computer/access point to use ai"*

## Goal

Any machine that runs a GPN node **also serves the GPN access-point API**. There is then no
single entry point: a client can call *any* node, and that node routes the job to the best idle
provider (on-chain provider discovery), with the same on-chain settlement.

**And the personal case is the first one (owner, 2026-12-30 09:37):** a user's own computer is
their gate to the network. Their node's local access point (loopback, no token) is where their
AI client points — `http://127.0.0.1:8092/v1/chat/completions` (OpenAI-compatible) — and the job is
routed to the best idle GPU in the network (their own provider included, when idle). No account,
no website needed: run the installer → `127.0.0.1:8092` answers like an OpenAI API.


## What exists today (measured 2026-12-30)

- **An access point is the `gpn_scheduler` process** — an HTTP API (default `:8092`):
  `/v1/chat/completions`, `/v1/images/generations`, `/v1/audio/speech`, `/v1/finetunes`,
  `GET /assignments` (pull leases), `POST /result/{id}`, `/api/network`, `/pricing`, …
- It is **a separate install** (`install-accesspoint.sh`, `gpn-accesspoint.service`); today one
  public AP is listed on `gpncoin.ai/access-points`. The website's Cloudflare worker talks to a
  **single** AP (`AP_URL` / `AP_JOB_URL` + `AP_TOKEN`) — if that AP is down, the site's API is down.
- Providers are **discovered on-chain** (`ComputeMarketplace::ProviderEndpoints`) and the transport
  is **PULL** (the provider long-polls `GET /assignments`), so an AP does not need to reach
  providers: any node that can read the chain can route a job.
- The marketplace fee (5 %) goes to the fee sink — not to the AP — so adding APs needs no
  economic change.
- Access points are permissionless by design (GPN-MASTER-REFERENCE §6.1: "anyone can run an
  access point").
- A node today is a supervisor (`gpn_node`) with children: `node`, `heartbeat`, `provider`,
  `diffuse`, `ml`, `finetune` (status line: `children=6 …`).

## What "every node is an access point" means

1. **The node supervisor runs an access point.** `gpn_node`'s child list gains `ap` (the
   `gpn_scheduler` binary, already in the release bundle) — started, watched, restarted, shown in
   the dashboard's Processes table and the `[status]` line like the other children. No separate
   `install-accesspoint.sh` required.
2. **Local first, public when dialable.** Every node's AP listens on loopback (`127.0.0.1:8092`,
   configurable) — so the operator and anything on the box/LAN can use it. A node **advertises** a
   public AP URL only when it is actually reachable (backbone / dialable / site-gateway); a leaf
   behind NAT must not publish a URL nobody can open.
3. **Directory, not a single URL.** A node's heartbeat / the network directory gains an
   `access_points` list: `[{peer_id, address, url, version, last_seen}]` — derived from the same
   dialability decision. `gpncoin.ai/api/v1/*` (worker) and the `/access-points` page use that
   list (ordered/failover) instead of one hard-coded `AP_URL`; one AP dying must not take the
   site's API down.
4. **Auth for public APs.** Today non-loopback AP calls need `GPN_AP_TOKEN` (a shared bearer, used
   by the site proxy). With many APs the public surface must work without a single shared secret:
   either the website keeps proxying with a per-AP token the directory carries (minted by the AP
   and published for the directory), or the AP accepts public calls with per-IP rate limits
   (same limits the worker enforces today). Non-loopback admin endpoints (`/api/node-report`
   is public; `POST /result` stays token-bound) keep their current rules.
5. **Routing is unchanged.** Still: capability filter → idle → lowest latency → lease → PULL →
   `accept_job` → result → settlement. Any node's AP sees the same chain and can route to any
   provider; the AP itself is **not** a provider and does not take a fee.

## Non-goals

- No staking/registration for APs — permissionless.
- No change to `MaxActiveJobs`/`MaxJobsPerProvider` or the settlement path.
- No AP-to-AP federation protocol in v1: each AP is a pure function of the chain + provider
  heartbeats. (An AP is stateless except leases it itself issued.)

## Phases (each independently shippable)

| phase | what | done when |
|---|---|---|
| 1 | supervisor child `ap`: start `gpn_scheduler` on loopback on every node (UI + `[status]` + dashboard process row) | a fresh installer node runs an AP without `install-accesspoint.sh`; `/v1/models` answers locally — **the user's own computer is their AI entry point** (loopback, no token) |
| 2 | directory: heartbeat/directory carries the node's AP URL; `/api/network` exposes `access_points` | `/api/network` lists every dialable node's AP with its URL; leaf nodes list none |
| 3 | client side: worker + `/access-points` page use the directory list (failover) instead of one `AP_URL` | killing the first AP leaves `gpncoin.ai/api/v1/models` answering via another node |
| 4 | auth: per-AP token in the directory (or public rate-limited) + tests | a job submitted to a second node's AP completes and settles on-chain |

## Open questions for the owner

1. **Public exposure**: should a dialable node auto-advertise its AP publicly (proposal: yes, same
   as it advertises its p2p address), or be opt-in (`GPN_AP_PUBLIC=1`)?
2. **Auth**: public per-IP-rate-limited API on every node (no token) vs. per-AP token published
   in the directory for the website to use? (Proposal: per-AP token in the directory; the site
   never needs a token for the user, it holds the AP's own token.)
3. **Port**: keep `:8092` (works with current AP docs/firewall rules) on every node, or one
   shared port with the p2p/rpc? (Proposal: `:8092`.)
4. **Local UI**: beyond the OpenAI-compatible endpoint on loopback, do we also want a chat box in
   the node dashboard ("use AI on this computer")? (Proposal: yes, phase 1b — a small chat tile on
   the dashboard that posts to the node's own AP.)
