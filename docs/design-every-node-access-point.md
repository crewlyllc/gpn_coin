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

### Local-first rule (owner, 2026-12-30 09:44)

> *"when the user uses their own node, it automatically goes to their own computer, but if their
> computer is busy, as in their own gpu is running an ai process or is running something that's not
> gpn (your idle function on the dashboard) then it gets routed to other computers on the gpn
> network. Running on your own gpu is free, but running on other gpu costs gpn."*

A request arriving at a node's **own** access point is routed in this order:

1. **This computer's GPU, if it is free** → run locally, **free** (no GPN charge, no marketplace
   escrow, no on-chain job). This is the default path when the user's own GPU is idle.
2. **Otherwise → another computer on the GPN network** (capability filter → idle → lowest latency,
   the existing routing) → **costs GPN** (marketplace price, escrow, settlement — unchanged).

"Busy" means any of the node's own availability signals, the same ones the dashboard already
shows:

- **idle mode active** — the operator pressed *Go idle*, or the **auto-idle** rule fired ("Step
  aside automatically when my other GPU work runs": ≥ 40 % util from non-GPN work on a 30-min
  window);
- **the GPU is on a GPN job already** (capacity = 1, one job at a time);
- the local provider is **down / not serving** (`serving` reason ≠ ok) or lacks the model.

So a user who stepped aside to game, or whose card is busy, still gets an answer — from the
network, paid in GPN — instead of a stall; and when their card is free they pay nothing.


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
| 1 | supervisor child `ap`: start `gpn_scheduler` on loopback on every node (UI + `[status]` + dashboard process row) + **local-first route**: own idle GPU → free, busy/idle-mode → network in GPN | a fresh installer node runs an AP without `install-accesspoint.sh`; `/v1/models` answers locally; a local chat runs on the own GPU at $0 when free, and is routed to another node (GPN priced) when idle mode is on or the card is busy |
| 1b | dashboard: **two pages — Chat (default) and Node** (tabs at the top; existing cards move behind Node); Chat posts to the node's own AP and says which route answered + the price | opening `127.0.0.1:8099` lands on Chat; a message is answered (own GPU or network) with the route/price shown; the Node tab renders all existing cards + processes |
| 2 | directory: heartbeat/directory carries the node's AP URL; `/api/network` exposes `access_points` | `/api/network` lists every dialable node's AP with its URL; leaf nodes list none |
| 3 | client side: worker + `/access-points` page use the directory list (failover) instead of one `AP_URL` | killing the first AP leaves `gpncoin.ai/api/v1/models` answering via another node |
| 4 | auth: per-AP token in the directory (or public rate-limited) + tests | a job submitted to a second node's AP completes and settles on-chain |

## Decisions (owner, 2026-12-30 09:49)

> *"Let's go with your design, but can we put the chat page on the dashboard page? As in have the
> chat be page 1, and the rest be page 2?"*

1. **Public exposure — auto when dialable.** A dialable (backbone) node advertises its AP URL like
   its p2p address; a leaf behind NAT stays loopback-only and advertises nothing.
2. **Auth — per-AP token in the directory.** The AP mints its own token (as today's
   `GPN_AP_TOKEN`), the directory carries it for the site to use; the user never sees a token.
   Loopback (a user's own computer) needs no token.
3. **Port — `:8092`** on every node, one default; the AP must only bind `0.0.0.0` when the node is
   dialable, loopback otherwise.
4. **Local UI — the dashboard IS the chat, page 1.** The node's dashboard becomes two pages:
   - **Page 1 — Chat (default):** a chat box on `127.0.0.1:8099` that posts to the node's own
     access point (`127.0.0.1:8092/v1/chat/completions`) — i.e. own idle GPU = free, busy/idle
     mode = network = GPN. Shows which route answered ("your GPU" / "GPN network · node …") and
     the price (0 GPN or the GPN charge).
   - **Page 1 also explains how to use the same endpoint from code, and how to connect it to
     OpenClaw** (owner, 2026-12-30 09:51: *"on the chat page, it should also explain how to use it
     via code, or connect it to openclaw"*). Two small, copy-buttoned blocks under the chat:
     - **Use from code** — the OpenAI-compatible endpoint of *this* node:
       ```bash
       curl http://127.0.0.1:8092/v1/chat/completions \
         -H 'content-type: application/json' \
         -d '{"model":"qwen2.5:7b","messages":[{"role":"user","content":"hello"}]}'
       ```
       and the SDK form (`OpenAI(base_url="http://127.0.0.1:8092/v1", api_key="local")`), model
       ids filled from the node's own `/v1/models` (not hard-coded).
     - **Connect OpenClaw** — the JSON5 provider snippet (verified against
       `docs/concepts/model-providers.md`, "Local proxies"):
       ```json5
       // models.providers in ~/.openclaw/openclaw.json
       gpn: {
         baseUrl: "http://127.0.0.1:8092/v1",
         apiKey: "local",            // loopback needs no token
         api: "openai-completions",
         models: [{ id: "qwen2.5:7b", name: "GPN (your node)" }],
       }
       ```
       then `openclaw models set gpn/qwen2.5:7b`. With the same honest caveats the FAQ carries:
       testnet, consumer-sized models — check tool-calling / long context before relying on it.
       (Everything on the page is `127.0.0.1` — a user's own node. The public site URL stays
       `https://gpncoin.ai/api/v1`.)
   - **Page 2 — Node:** everything the dashboard is today (Status, Idle mode, Your referral code,
     Share your node, Second coin, Solana staking, Other earnings, Processes).
   Two tabs at the top (Chat | Node); Chat is what opens by default. The existing page's markup
   and JS stay intact — it just moves behind the second tab.

### Done when (row 450 adds this)

- Opening `http://127.0.0.1:8099` lands on **Chat**; a question typewritten there is answered
  through the node's own AP (own GPU if free, else the network), with the route + price shown.
- The Chat page shows the **Use from code** and **Connect OpenClaw** blocks with copy buttons,
  and the curl/SDK snippets work as pasted (checked against a live `/v1/chat/completions`).
- The **Node** tab still renders all existing dashboard cards and the processes table.

