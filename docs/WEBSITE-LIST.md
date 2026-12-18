# Website list — the website lane (separate from GPN-LIST.md)

Created 2026-12-18 (owner: *"392/420 are not GPN related, they're website related, so let's move it
off of the gpn list and start a new list for website items"*).

**Website items do not gate a GPN release and are not bundled into a version.** The site deploys
on push (Cloudflare Workers Builds, its own CI workflow `ci-website.yml`); a website change is a
separate lane (owner 2026-12-14). The GPN release loop does not read this file.

State words are the same four as `GPN-LIST.md`: `NEW` · `IN-PROGRESS` · `COMPLETE` · `BLOCKED`.

| id | state | item | evidence / next |
|---|---|---|---|
| W1 | BLOCKED | **Twelve sitemap URLs have had zero Search Console impressions for two consecutive 28-day windows — and `/chat`, which does rank, is not in the sitemap** (was GPN row 392). Measured from `scripts/gsc.py` windows 2026-11-02..11-30 and 2026-11-09..12-07: `sitemap.xml` lists 26 URLs, 15 appear in the pages report, same 12 absent both weeks (`/referrals`, `/docs/wallet`, `/docs/updates`, `/docs/node-gui-and-idle`, `/docs/provider-address-and-models`, `/docs/second-coin-mining`, `/docs/solana-staking`, `/buy`, `/abuse`, `/earn-with-gpu`, `/ai-inference`, `/gpu-mining`); `/chat` gets 14 impressions at pos 7.1 while missing from the sitemap. | Awaiting the disposition decision (keep-and-improve vs redirect duplicate-intent pages; `docs/NEEDS-TRIAGE.md` 2026-12-10). |
| W2 | BLOCKED | **`/` ranks below position 20 and has declined for three consecutive 28-day windows — 24.9 now, with 46 impressions and 1 click** (was GPN row 420). Window 2026-11-16..2026-12-14; prior windows 6.2 → 18.0 → 21.7-23.8; the homepage lost the `gpn`-brand query (pos 82.5) while `/chat` holds it. | Awaiting the content/markup decision for `/` (head-term authority, not a markup defect; evidence row 420). |

## Moved here from GPN-LIST.md (2026-12-18)

- 392 → **W1**
- 420 → **W2**
