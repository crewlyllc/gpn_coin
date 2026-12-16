# Install GPN — pick your situation

*The install in one page, organised by what you actually have. Every section is short; the deeper
reference is [Run a node](run-a-node).*

**In one line:** you run one command, it installs a wallet, Ollama, the miner and the AI provider,
and your computer starts mining GPN and answering AI questions. It takes about 10 minutes.

---

## 1. I have a Windows PC at home

1. Open the [download page](https://gpncoin.ai/download) and find **Install a node → Windows**.
2. Press **Copy** on the code box.
3. Open **PowerShell** (Start → type *PowerShell* → Enter), paste (right-click), press **Enter**.
4. When it asks whether to run, type `Y` and press Enter.

The installer installs Ollama, creates a wallet, sets autostart and starts the node. When it
finishes, the dashboard opens at **http://127.0.0.1:8099**.

**Requires:** Windows 10 (1809+) or newer, a graphics card with 4 GB of memory, 8 GB RAM, 20 GB
free disk.

## 2. I have a Linux PC or server

```bash
curl -L -o gpn-linux.tar.gz https://github.com/crewlyllc/gpn_coin/releases/download/linux-latest/gpn-linux.tar.gz
mkdir -p gpn && tar -xzf gpn-linux.tar.gz -C gpn && cd gpn
./install.sh
```

Ubuntu 22.04 or newer. The installer sets up systemd **user** units and `loginctl enable-linger`
so the node starts at boot, not just at login. Logs: `journalctl --user -u gpn-fleet -f`.

## 3. I have a gaming PC and I play games

Same install as above. Two things to know:

- **Press Idle** on the dashboard (or `gpn_node idle 60`) to pause mining and AI work for a while
  — the node stays online and synced, it just stops using the GPU.
- Or turn on **step-aside** (dashboard switch): when it sees another program using the graphics
  card (a game, a render, a local model), it pauses by itself and resumes when the card is quiet.

## 4. My GPU is old (or small)

A card at **250 GFLOPS** qualifies — that includes GPUs from around 2014. What matters is
**4 GB of VRAM**. A 4–6 GB card mines and serves small models; 8 GB+ is recommended if you want to
serve bigger ones. Integrated graphics cannot. A stale driver — not age — is what usually breaks
an old card.

## 5. I'm behind a home router / CGNAT / no port forwarding

**You don't need to do anything.** A leaf node dials out and *pulls* work; no inbound port is
required to earn. Port-forwarding / UPnP / IPv6 only makes your node *dialable* (a backbone
candidate) — it is never a gate on serving. See
[Make your node dialable](run-a-node#make-your-node-dialable) if you want that.

## 6. I have an AMD / Radeon card

**Mining works** — it uses OpenCL (`rocm-opencl-runtime` on Linux, the AMD OpenCL driver on Windows;
reboot after installing). **Serving LLMs** works on Linux via ROCm for RX 6000/7000 cards; on
Windows Ollama's ROCm support is limited and an AMD box may fall back to CPU — mining still works,
AI jobs are just slower. Prefer Linux for full AMD GPU serving.

## 7. I want to run it on a headless server / over SSH

Same Linux install. `install.sh` is non-interactive; the wallet is created for you. Add
`GPN_REF=<code>` to pass a referral code. Everything after that is the dashboard (bound to
127.0.0.1 — use `ssh -L 8099:127.0.0.1:8099 host` to see it) or `gpn_node --diagnose`.

## 8. I just want to try the AI (no install)

Open **[the chat](https://gpncoin.ai/chat)** and type. No account, no download, no payment. Or
point any OpenAI-compatible client at `https://gpncoin.ai/api/v1` (any placeholder key).

## 9. Something went wrong

→ **[Troubleshooting](https://gpncoin.ai/download#troubleshooting)** — the built-in
`gpn_node --diagnose`, where the logs are, and the six most common failures with their fix.

Quick checks, in order:

1. `gpn_node --diagnose` — every line is PASS or tells you what to do.
2. Dashboard at `http://127.0.0.1:8099` — status, peers, GPU.
3. Windows log `C:\gpn\node.log` · Linux `journalctl --user -u gpn-fleet --since -15m`.
4. Ask: [contact](https://gpncoin.ai/contact) · [Discord](https://discord.gg/ANCXERZqz) · [FAQ](https://gpncoin.ai/faq).

---

## What is NOT needed

- No account, no signup, no API key.
- No fixed IP, no port forwarding.
- No purchase of any coin.
- No wallet setup by hand — the installer makes one.
