#!/usr/bin/env python3
"""Render docs/*.md into static HTML under website/docs/.

The site itself has NO build step at serve time: this script is run by a human
(or CI) when docs change, and the generated HTML is committed. Cloudflare Pages
serves website/ as-is.

Usage:  /usr/bin/python3 scripts/build-site-docs.py [--date YYYY-MM-DD]

The generated HTML is committed and served with clean URLs (/docs/<slug>), so the
templates here must never emit `.html` — see commit 6980e71. `--date` pins the
"Last generated" stamp so a regeneration can be proven to be a no-op apart from
intended content changes.
"""
import datetime
import pathlib
import re
import sys

import markdown

ROOT = pathlib.Path(__file__).resolve().parent.parent
DOCS = ROOT / "docs"
OUT = ROOT / "website" / "docs"
SITE = "https://gpncoin.ai"
TODAY = datetime.date.today().isoformat()

# slug -> (source markdown, nav title, description, notice)
PAGES = {
    "install": (
        "install.md",
        "Install GPN — pick your situation",
        "Install GPN by situation: Windows PC, Linux, gaming PC, old GPU, behind a router/CGNAT, "
        "AMD card, headless server, or just trying the AI. One short section each.",
        None,
    ),
    "run-a-node": (
        "run-a-node.md",
        "Run a GPN node — mine and serve AI on one GPU",
        "Run a GPN node in one command: GPU proof-of-work mining plus AI inference on the same card, "
        "one job at a time. Install, config, ports, dialability (port-forward / UPnP / CGNAT), troubleshooting.",
        None,
    ),
    "whitepaper": (
        "GPN-WHITEPAPER.md",
        "Whitepaper",
        "GPN whitepaper v0.96 (draft): a GPU-native network for mining and AI compute.",
        "Whitepaper v0.96 is a draft. A node is always miner + AI provider: mining is the "
        "default and the GPU yields to an assigned job. See "
        "<a href='technical-overview'>Technical overview</a> for the shipped model.",
    ),
    "technical-overview": (
        "GPN-TECHNICAL-OVERVIEW.md",
        "Technical overview",
        "A short technical summary of GPN: node model, mining, AI marketplace, escrow and settlement.",
        None,
    ),
    "one-pager": (
        "GPN-ONE-PAGER.md",
        "One-pager",
        "GPN in one page: the problem, the fix, how it works, and the token.",
        None,
    ),
    "wallet": (
        "wallet.md",
        "Wallet",
        "gpn_wallet: a node-free wallet for holding and moving GPN — sr25519, plus post-quantum "
        "ML-DSA-65 keys and PQ-signed extrinsics.",
        None,
    ),
    "fast-sync": (
        "fast-sync.md",
        "Fast sync",
        "Snapshots, checkpoints, and why a fresh GPN node re-verifies Ethash seals.",
        None,
    ),
    "peer-discovery": (
        "peer-discovery.md",
        "Peer discovery",
        "How a GPN node finds peers: static bootnodes, seed lists, DNS seeds and the security model.",
        None,
    ),
    "downloads": (
        "downloads.md",
        "Download the GPN node for Windows or Linux",
        "Download and verify the GPN node: Windows .zip and Linux .tar.gz, with the manifest's sha256, "
        "a one-command install and a checksum check before you run it.",
        None,
    ),
    "mainnet-launch-runbook": (
        "mainnet-launch-runbook.md",
        "Mainnet launch runbook",
        "Operational checklist for the mainnet launch: genesis, keys, bootstrap and go/no-go.",
        "Mainnet has not launched. This is the internal runbook, published for transparency; it is not a launch announcement.",
    ),
    "updates": (
        "updates.md",
        "Updates",
        "Auto-update, the minimum-version cutoff and release signing: why an old node is a network problem.",
        None,
    ),
    "node-gui-and-idle": (
        "node-gui-and-idle.md",
        "Node dashboard and Idle mode",
        "The node dashboard, and Idle mode: pause mining and AI work without leaving the network.",
        None,
    ),
    "provider-address-and-models": (
        "provider-address-and-models.md",
        "Provider address and models",
        "Publishing a dialable provider address, VRAM gating and the public model catalogue.",
        None,
    ),
    "design-assume-valid-checkpoint": (
        "design/design-assume-valid-checkpoint.md",
        "Design: assume-valid checkpoint",
        "Design note on the fast-sync checkpoint mechanism.",
        None,
    ),
    "second-coin-mining": (
        "second-coin-mining.md",
        "Second-coin mining (dual mining)",
        "Run a second, non-GPN miner beside your node on the same card: per-card coin, payout "
        "address and intensity, paused for every AI job.",
        None,
    ),
    "solana-staking": (
        "solana-staking.md",
        "Solana staking",
        "Delegate your own SOL to a Solana validator from the node's own keypair — keys local, "
        "nothing staked by default, devnet first.",
        None,
    ),
}

# The site serves clean URLs: /docs/<slug>, /download, /ai, … (see commit 6980e71,
# "seo: 301 the .html URLs, clean the sitemap and internal links"). Every URL this
# generator emits MUST be clean — emitting .html silently reverts that SEO fix.
# markdown source path -> generated slug (for links that don't map 1:1)
LINK_MAP = {
    "design/design-assume-valid-checkpoint.md": "design-assume-valid-checkpoint",
}

# markdown source file name -> published slug, so intra-docs .md links stay clean
SRC_TO_SLUG = {src: slug for slug, (src, _t, _d, _n) in PAGES.items()}
SRC_TO_SLUG.update(LINK_MAP)

NAV = [
    ("..", "Home", "index"),
    ("../download", "Download", "download"),
    ("../deploy", "Deploy", "deploy"),
    ("../ai", "AI", "ai"),
    ("../chat", "Chat", "chat"),
    ("../access-points", "Access Points", "access-points"),
    ("../nodes", "Nodes", "nodes"),
    ("../buy", "Buy GPN", "buy"),
    ("./", "Docs", "docs"),
    ("..#join", "Join us", "join"),
]

HEAD = """<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>{title} — GPN docs</title>
<meta name="description" content="{desc}" />
<meta name="theme-color" content="#07090f" />
<link rel="canonical" href="{url}" />
<meta property="og:site_name" content="GPN" />
<meta property="og:type" content="article" />
<meta property="og:url" content="{url}" />
<meta property="og:title" content="{title} — GPN docs" />
<meta property="og:description" content="{desc}" />
<meta name="twitter:card" content="summary" />
<meta name="twitter:title" content="{title} — GPN docs" />
<meta name="twitter:description" content="{desc}" />
<link rel="icon" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'%3E%3Crect width='32' height='32' rx='7' fill='%237c6cff'/%3E%3Ctext x='16' y='22' font-size='16' font-family='sans-serif' font-weight='700' text-anchor='middle' fill='%2307090f'%3EG%3C/text%3E%3C/svg%3E" />
<link rel="stylesheet" href="../assets/style.css" />
<link rel="stylesheet" href="../assets/docs.css" />
</head>
<body>
<a class="skip-link" href="#main">Skip to content</a>

<header class="site-header">
  <div class="wrap nav">
    <a class="brand" href=".." aria-label="GPN home"><span class="dot" aria-hidden="true">G</span><span>GPN<br><small>GPU-NATIVE NETWORK</small></span></a>
    <button class="nav-toggle" id="nav-toggle" aria-expanded="false" aria-controls="nav-links" aria-label="Toggle navigation">☰</button>
    <nav class="nav-links" id="nav-links" aria-label="Primary">
      {nav}
    </nav>
    <div class="nav-actions"><button class="theme-toggle" id="theme-toggle" aria-pressed="false" title="Switch theme">☾</button></div>
  </div>
</header>
"""

FOOT = """
<footer class="site-footer">
  <div class="wrap">
    <div class="foot-grid">
      <div><a class="brand" href=".." style="margin-bottom:10px"><span class="dot" aria-hidden="true">G</span> <span>GPN</span></a><p class="muted" style="max-width:320px">A GPU-native network for mining and AI compute. <em>Get paid for the GPU time you're wasting.</em></p></div>
      <div><h4>Product</h4><a href="../download">Download</a><a href="../deploy">Deploy</a><a href="../ai">Access the AI</a><a href="../access-points">Access Points</a><a href="../nodes">Live nodes</a></div>
      <div><h4>Learn</h4><a href="./">Docs</a><a href="whitepaper">Whitepaper</a><a href="one-pager">One-pager</a><a href="technical-overview">Technical overview</a><a href="run-a-node">Run a node</a><a href="downloads">Downloads</a><a href="updates">Updates</a></div>
      <div><h4>Project</h4><a href="https://github.com/crewlyllc/gpn_coin" rel="noopener">Source on GitHub</a><a href="wallet">Wallet</a><a href="provider-address-and-models">Provider address &amp; models</a><a href="second-coin-mining">Second-coin mining</a><a href="solana-staking">Solana staking</a><a href="node-gui-and-idle">Node GUI &amp; idle</a><a href="../buy">Token &amp; purchasing</a><a href="../abuse">Abuse policy</a><a href="..#join">Join the team</a></div>
    </div>
    <div class="foot-bottom">
      <p class="small muted">© <span data-year>2026</span> GPN · Public testnet. Not investment advice.</p>
      <p class="small muted">Testnet only — tokens here have no monetary value.</p>
    </div>
  </div>
</footer>

<script src="../assets/app.js"></script>
</body>
</html>
"""


def nav_html(active):
    out = []
    for href, label, key in NAV:
        cur = ' aria-current="page"' if key == active else ""
        out.append(f'<a href="{href}"{cur}>{label}</a>')
    return "\n      ".join(out)


def dedent_list_fences(text):
    """Fenced blocks indented 1-3 spaces inside list items are not recognised by
    python-markdown. Dedent them to column 0 so they render as real code blocks."""
    lines = text.splitlines()
    out = []
    in_fence = False
    indent = 0
    for line in lines:
        m = re.match(r"^(\s{1,3})(```.*)$", line)
        if m and not in_fence:
            in_fence = True
            indent = len(m.group(1))
            out.append(m.group(2))
            continue
        if in_fence:
            out.append(line[indent:] if line.startswith(" " * indent) else line)
            if line.strip().startswith("```"):
                in_fence = False
            continue
        out.append(line)
    return "\n".join(out)


def md_to_html(text):
    md = markdown.Markdown(
        extensions=["toc", "tables", "fenced_code", "sane_lists", "attr_list"],
        extension_configs={"toc": {"permalink": False, "toc_depth": "2-3"}},
    )
    body = md.convert(dedent_list_fences(text))
    toc = md.toc
    return body, toc


def rewrite_links(html):
    """Point intra-docs .md links at their clean generated URLs (/docs is the base)."""
    def repl(m):
        target = m.group(1)
        if re.match(r"^[a-z]+:", target) or target.startswith("#"):
            return m.group(0)
        path, sep, frag = target.partition("#")
        if path:
            if path in SRC_TO_SLUG:
                path = SRC_TO_SLUG[path]
            elif path.endswith(".md"):
                path = path[:-3]
            if path.endswith(".html"):
                # clean URLs: drop the extension the 301 exists to hide
                path = path[:-5]
                if path in ("index", "../index"):
                    path = path[: -len("index")] or "./"
            target = path + sep + frag
        return f'href="{target}"'
    return re.sub(r'href="([^"]+)"', repl, html)


def split_title(text, fallback):
    lines = text.splitlines()
    for i, line in enumerate(lines):
        if line.startswith("# "):
            title = line[2:].strip()
            rest = lines[:i] + lines[i + 1:]
            return title, "\n".join(rest)
    return fallback, text


def write_page(slug, src, title, desc, notice):
    text = (DOCS / src).read_text(encoding="utf-8")
    page_title, body_md = split_title(text, title)
    body, toc = md_to_html(body_md)
    body = rewrite_links(body)
    if toc:
        toc = rewrite_links(toc)

    notice_html = ""
    if notice:
        notice_html = f'<div class="doc-notice" role="note">{notice}</div>\n'

    html = HEAD.format(
        title=title, desc=desc, site=SITE, slug=slug,
        url=f"{SITE}/docs/{slug}", nav=nav_html("docs"),
    )
    html += f"""
<main id="main" class="doc-main">
  <div class="wrap doc-wrap">
    <nav class="crumbs" aria-label="Breadcrumb"><a href="..">Home</a> / <a href="./">Docs</a> / <span>{title}</span></nav>
    {notice_html}<article class="prose">
<h1>{page_title}</h1>
{body}
    </article>
    <p class="doc-updated small muted">Last generated {TODAY} from the project documentation set.</p>
  </div>
</main>
"""
    html += FOOT
    (OUT / f"{slug}.html").write_text(html, encoding="utf-8")
    print(f"wrote website/docs/{slug}.html ({len(html)} bytes)")


def write_index():
    cards = []
    meta = {
        "install": ("Start here — pick your situation", "The install in one page: Windows, Linux, gaming PC, old GPU, router, AMD, server, or just the AI."),
        "run-a-node": ("Reference — run a node", "The full node reference: config, dialability, ports, troubleshooting."),
        "downloads": ("Downloads", "Rolling Windows / Linux / macOS release builds."),
        "technical-overview": ("Technical overview", "Node model, mining, marketplace, escrow in a few pages."),
        "whitepaper": ("Whitepaper", "The full design paper (v0.9 draft)."),
        "one-pager": ("One-pager", "The whole thesis on one page."),
        "wallet": ("Wallet", "Hold and move GPN without running a node — sr25519 or post-quantum ML-DSA-65 keys."),
        "fast-sync": ("Fast sync", "Snapshots, checkpoints and sync times."),
        "peer-discovery": ("Peer discovery", "Bootnodes, seed lists and DNS seeds."),
        "mainnet-launch-runbook": ("Mainnet launch runbook", "Operational go/no-go checklist (internal, published for transparency)."),
        "updates": ("Updates", "Auto-update, minimum version and release signing."),
        "node-gui-and-idle": ("Node dashboard + Idle mode", "Pause the GPU without leaving the network."),
        "provider-address-and-models": ("Provider address and models", "Dialable address, VRAM gating, model catalogue."),
        "second-coin-mining": ("Second-coin mining", "Mine a second coin on the same card, paused for every AI job."),
        "solana-staking": ("Solana staking", "Delegate your own SOL from the node's own keypair — keys local, nothing staked by default."),
    }
    for slug, (label, blurb) in meta.items():
        _src, _title, _desc, _notice = PAGES[slug]
        cards.append(
            f'<a class="doc-card" href="{slug}"><b>{label}</b><span>{blurb}</span></a>'
        )

    html = HEAD.format(
        title="Documentation",
        desc="GPN documentation: run a node, downloads, technical overview, whitepaper, wallet and peer discovery.",
        site=SITE,
        slug="index",
        url=f"{SITE}/docs/",
        nav=nav_html("docs"),
    )
    html += f"""
<main id="main" class="doc-main">
  <div class="wrap doc-wrap">
    <span class="kicker">Docs</span>
    <h1>GPN documentation</h1>
    <p class="lede">Guides for operators and users. These pages are generated from the project's Markdown
      docs and served statically here on <b>gpncoin.ai</b>.</p>

    <div class="doc-notice" role="note"><b>Status:</b> the docs are being migrated to this domain. Pages
      listed below are published; guides not listed here are still only in the source repository, which is
      private today (access on request). If a page looks stale, the repository is the source of truth.</div>

    <div class="doc-grid">
      {''.join(cards)}
    </div>

    <h2>Quick links</h2>
    <ul>
      <li><a href="run-a-node#make-your-node-dialable">Make your node dialable</a> — port-forwarding, UPnP, CGNAT.</li>
      <li><a href="../download">Download &amp; install</a> — one-command installers and release artifacts.</li>
      <li><a href="../deploy">Deploy</a> — node, access point, Windows path, config and ports.</li>
      <li><a href="../ai">Use the AI marketplace</a> — OpenAI-compatible chat and the job API.</li>
    </ul>

    <p class="doc-updated small muted">Last generated {TODAY}.</p>
  </div>
</main>
"""
    html += FOOT
    (OUT / "index.html").write_text(html, encoding="utf-8")
    print(f"wrote website/docs/index.html ({len(html)} bytes)")


def main():
    global TODAY
    args = sys.argv[1:]
    for i, arg in enumerate(args):
        if arg.startswith("--date="):
            TODAY = arg.split("=", 1)[1]
        elif arg == "--date" and i + 1 < len(args):
            TODAY = args[i + 1]
    datetime.date.fromisoformat(TODAY)  # fail loudly on a malformed stamp
    OUT.mkdir(parents=True, exist_ok=True)
    for slug, (src, title, desc, notice) in PAGES.items():
        write_page(slug, src, title, desc, notice)
    write_index()


if __name__ == "__main__":
    main()
