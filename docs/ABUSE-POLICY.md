# GPN abuse and lawful-request policy (v0, 2026-11-27)

**Status:** in force from 2026-11-27. Interim: the owner answers personally. It exists so that the
provenance mark and the job registry have someone who can act on them, and so that what the site
claims is something we can actually deliver.

## 1. What a report must contain

We act on a **specific artifact**, not on a category of concern:

- the image or audio file (or its sha256), **and**
- what it shows/says and why it is unlawful or harmful, and
- who is reporting (contact address) and in what capacity.

A report that cannot point at a file is answered with this policy, not with data. This is deliberate:
the registry exists to resolve a specific artifact to the job that produced it, not to answer
fishing expeditions about accounts.

## 2. What we can and cannot tell you

| We can | We cannot |
|---|---|
| verify whether an artifact carries a GPN mark, and read its job id | tell whether an unmarked file is *not* from GPN — the mark may have been stripped |
| state the model, provider, timestamp and prompt **hash** for that job | produce the prompt text after the retention window, or at all if it was never stored |
| state whether the request was paid, and the channel it settled on | identify a person: we hold an address, not an identity |
| produce a signed export of the record, verifiable with the GPN release key | prevent future misuse — attribution is after the fact |

**Retention: 12 months from job creation.** A job older than that has no registry entry; the artifact's
mark still shows a GPN job produced it, but not who asked. The registry enforces this itself
(`gpn_agent::abuse::RETENTION_DAYS = 365`; every append sweeps records older than the window), so the
promise is a code path, not a sentence.

**Implemented 2026-11-28 (row 304).** The registry keeps one record per created artifact job —
requester (resolved from chain at export time), provider, model, the prompt's **SHA-256 digest** and
its character count, and the creation time. The prompt text is never stored. Two routes on an access
point make it usable:

- `POST /v1/abuse/report` — the public intake. Send the artifact as base64 `image` or `audio`; the mark
  is read, the report is bound to the artifact's own sha256, and the answer carries a `report_id`, the
  verdict and the job id when the mark verified. It never returns an identity.
- `GET /abuse/evidence/<report_id or job_id>` — operator only (the access point's host, or a holder of
  its API token; anyone else gets `403`). It answers the evidence package described in §2, signed with
  the GPN release key (`signing_key` = the key every node already trusts), so a recipient can verify
  the record without trusting us. `prompt_stored` is always `false`.

**The mapping is not public.** A job id is written into the artifact's mark, so the public API must not
turn one into an account: `GET /job/<id>` on an access point answers the job's `state` and `price_base`
and sets `requestor` to `null` with an `identity_redacted` note for any caller that is not the operator
(the access point's own host, or a holder of its API token). Only the abuse process in §3 resolves a job
id to the account that requested it. Implemented 2026-11-28 (row 303); enforced by
`row_303_an_anonymous_caller_cannot_resolve_a_job_to_its_requester` and
`website/tests/provenance-disclosure.test.js`.

## 3. Who answers, and how fast

- **Interim contact: the owner.** Reports go to the GPN contact address published on gpncoin.ai and
  are answered within **5 business days** with either the record, a reason we cannot provide it, or a
  request for the specifics in §1.
  — Published 2026-11-28: the address is **crewlyllc@gmail.com** with the subject
  **"GPN abuse report"**, on the policy page `https://gpncoin.ai/abuse`
  (`website/abuse.html`, linked from `https://gpncoin.ai/contact`). The `POST /report` route on an
  access point is *not* this intake: it takes a target + category, records no artifact, and cannot
  trace a file to a requester.
- **2026-12-14 (owner): the job record now carries the requestor's IP address** alongside the job id,
  provider, model and prompt hash — so a job id says where the request came from, not only who served
  it. Prompt text is still never stored (hash only). This supersedes the earlier "requestor not
  recorded" wording on the site; the 12-month retention and the signed-export process are unchanged.
- Records are released as a **signed export** (a JSON record plus its signature), never as a
  screenshot or a verbal summary, so a third party can verify what we said.
- Requests that would require disclosing data about a **different** job, an account's history, or a
  provider's other customers are refused.

## 4. What providers are not

A provider runs the job it is handed. It does not see who asked, cannot refuse an individual job
without going offline, and is not the party the record identifies. **A report is answered about the
requester, not the machine.**

## 5. What the site may say

Permitted:

> Generated images and audio carry an invisible mark identifying the GPN job that produced them.
> If you believe an artifact was produced through GPN for an unlawful purpose, contact us with the
> file; we can verify the mark and, where a job record still exists (12 months), provide a signed
> record of the request.

Not permitted anywhere until this policy changes:

- "we identify users" (we hold addresses, not identities);
- "we cooperate with law enforcement" as a blanket statement (we answer specific, documented
  requests, through the owner);
- "watermarks cannot be removed" (they can).

## 6. Changing this policy

Any change needs the owner, and anything that widens what we claim must first widen what we can
actually do — the order matters, because a capability announced before it exists is how trust is
lost in one direction only.
