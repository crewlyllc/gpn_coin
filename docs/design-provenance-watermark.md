# Design — provenance marking for generated images and audio (2026-11-27)

**Status:** §3 (image path) is **implemented** as of 0.3.86 — `gpn-agent/gpn_provenance.py`
embeds a DWT-DCT-SVD mark in the green channel: since 0.3.109 a 64-bit payload
(version 4 | job id 44 | CRC-16) so 41-bit epoch-ms channel job ids fit (row 434);
the decoder still reads the 0.3.86–0.3.108 48-bit layout (version 4 | job id 28 |
CRC-16). `gpn_diffuse.py` refuses to publish an image whose mark does not read back after
crop-to-70% + resize + JPEG Q80; the provider rejects a result without a verified mark
(`check_provenance` in `gpn_diffusion_provider.rs`). Measured: PSNR 49.0-49.5 dB, the mark
survives the design attack on synthetic gradients, textured renders and real brand artwork,
0 false accepts over 28 unmarked images. §4 (audio) is implemented in the same release
(`gpn_audio_mark.py`, a 16-bit tag that reads back after a 128 kbps MP3 re-encode). §5
(detection) is **implemented** as of 0.3.86: `POST /v1/provenance/image` and
`POST /v1/provenance/audio` on the access point, anonymous by design, answering
`{verified, job_id, gpn_version, created_at}` from the same verifiers the embedding side uses
(`gpn_agent::provenance`, route in `gpn_scheduler`). §6-§8 (registry, abuse path) remain design
only. Owner request: an invisible/unhearable mark carrying GPN attribution and
something that traces to the requesting user.

**Square sizes: fixed 2026-11-28.** The embed self-check used to refuse 768x768 and 1024x1024 (a
1024 render was refunded rather than published). The cause was not the half-pixel phase but the payload
map: `(i % 32)*32 + (j % 32) mod 48` is not linear over Z_48 — 32*32 = 1024 ≡ 16 (mod 48) — so crossing
a tile boundary shifted the bit index by 16 and any image larger than one 32-block tile (512 px) carried
two rotations at once. The map is now `(16*i + 3*j) mod 48`, where every block-lattice shift is an exact
rotation; 512/768/1024 all publish and read back after the design attack (81/81 size x seed x content x
job-id combinations, PSNR 49.2-50.4 dB, 0 false accepts over 48 unmarked images).

**64-bit payload, 2026-12-16 (row 434).** Channel image/audio jobs use epoch-ms ids
(`1797409836069` ≈ 2^41), which the v1 28-bit field could not hold — every channel
render on 0.3.108 was refunded at embed. v2 is version(4) | job_id(44) | CRC-16 in
64 bits, with the linear map `(8*i + j) mod 64` (an 8x8-block tile = 128x128 px, a
full payload copy that survives a 70% crop of a 512 px render). The decoder tries v2
then the legacy v1 layout in the same alignment pass, so marks already in the wild
still verify. Audio needed no change: its 16-bit tag indexes `AudioTagTable`, which
stores the full 41-bit id.

**Known limit, measured 2026-11-28 (row 317):** a large flat or near-black region defeats the mark — a
brand asset on a black background is refused at 512 (best 0.43 margin) though the same content publishes
at 768 and 1024. The bit lives in `S[0]` of each LL block, and in a flat region that value is just the DC
level, which quantises to one bin everywhere; those blocks then vote in bulk and drown the informative
ones. A plain-background render is an ordinary case, so this is unfinished work, not a caveat.

Read this first: **no watermark survives a determined attacker.** A diffusion model can regenerate an
image; a re-encode, a crop, or a 30-second re-record defeats most schemes. What a watermark gives us
is **attribution against the honest-but-casual case** — someone reposting a GPN image or clip as
their own — not proof against someone who knows the mark exists and works to remove it. Anything we
tell the public must say exactly that.

## 1. Two layers, because one is strippable

| Layer | What it carries | Survives | Strippable by |
|---|---|---|---|
| **C2PA content credentials** (metadata) | full signed manifest: model, provider, job id, timestamp | metadata-aware tools show it | any re-encode, screenshots, most social uploads |
| **Robust invisible mark** (pixels / samples) | a short **GPN job id** (16–32 bits) | crop, resize, JPEG, MP3 at reasonable bitrates | regeneration, heavy editing, deliberate removal |

They are complementary: metadata is precise and dies easily; the pixel/sample mark is coarse and
survives. Together they answer "is this from GPN?" in the common case and "which job was it?" when
the mark is intact.

## 2. What the mark contains — an id, not an identity

A wallet address is 48 base58 characters ≈ 288 bits; a robust image watermark carries ~64–128 bits and
AudioSeal carries 16 bits. **Do not try to encode the user.** Encode a **job id**, and resolve it:

```
watermark payload  = version(4 bits) | job_id (28–44 bits) | checksum
registry (private) = job_id → { requester address, provider, model, prompt hash, created_at }
```

- **Traceability without putting identity in the file.** The artifact says "GPN job #7f3a91c2"; only
  our registry can say who asked for it.
- **Who may resolve it is a policy decision, not a technical one** (see §6). The API answers
  `verified: gpn|not-gpn` to anyone; identity resolution should be restricted.

## 3. Image path (`gpn-agent/gpn_diffuse.py`)

After the model produces the image, before the artifact is published:

```
DWT-DCT-SVD blind watermark (invisible-watermark / similar), payload = job id + checksum
  · embed strength tuned so PSNR ≥ 42 dB (visually identical)
  · verify by decoding the same image, then a crop+resize+JPEG-Q80 round-trip
  · reject the artifact if the mark cannot be decoded after the round-trip
```

**Do not** rely on deep models (Stable Signature) for v1: they require fine-tuning the generator and
tying us to specific checkpoints. A post-hoc transform works with any model we serve.

## 4. Audio path (`gpn-agent/gpn_audio.py`)

```
AudioSeal-style neural watermark (Meta's model is open) — 16-bit payload, designed to survive MP3
  · embed in the waveform before encoding, at the highest bitrate we ship
  · verify by decoding after MP3 encode/decode, and after a 10% truncation
  · reject if undecodable
```

16 bits is not enough for a job id alone → use a **per-epoch table**: 16-bit tag = (epoch, index) into a
rolling registry of the last N jobs. N = 65536 entries is months of jobs at current volume; retention
policy applies (§6).

**What shipped (row 301, 2026-11-28): a DSSS mark, not the neural model — and the measurement that
decided it.** AudioSeal 2.0 was installed on this host (`pip install audioseal`, 0.2.1, generator +
detector checkpoints fetched) and tested first. Its detector reported `prob 1.0` for every clip while the
16-bit message decoded at **12/16 bits regardless of payload, clip length (8 s and 20 s) or watermark
strength (alpha 1 and 3)**, with per-bit soft outputs stuck around 0.5. A model whose message channel
does not work on this install cannot carry a "decode or do not publish" gate, so the design goal was kept
(inaudible, 16-bit, survives MP3 + truncation) and the mechanism changed:

- `gpn_audio_mark.py`: every bit is spread by a pseudo-random chip sequence onto a 4 kHz carrier
  (2.5-5.5 kHz band, above most speech energy and inside a 128 kbps MP3 passband), 32-bit frame =
  16 data + 8 sync + 8 CRC-8, repeated for the whole clip; the verifier tries both carrier phases (I/Q),
  searches sample offsets (MP3 adds ~1.1k samples of encoder+decoder delay) and requires a CRC match.
- Amplitude is 10% of clip RMS (about -20 dB); it does not survive at 5% (measured: 0/6), which is
  recorded rather than hidden.
- **Measured** (`scripts/tests/test-audio-mark.py`, wired into `ci.yml`): 6/6 clean decodes at 5 s and
  6/6 at 8 s, **6/6 after a real 128 kbps MP3 re-encode**, **6/6 after a further 10% tail cut**, 0 false
  accepts on 15 unmarked clips, 16 kHz and 48 kHz clips decode, and two tags never cross-decode.
- The rolling table is `AudioTagTable` (`~/.gpn/provenance/audio-tags.json`, 65536 entries, mode 0600,
  atomic write, newest wins when the 16-bit space wraps).
- **The publish gate:** `gpn_audio.py` requires `job_id`, marks the waveform before the MP3 encode,
  re-reads the encoded file, and on an unreadable/mismatched tag deletes the file and returns
  `ok:false` — so an unmarked clip cannot be published. `gpn_diffusion_provider.rs` sends the job id and
  refunds a result whose `provenance` is missing or names another job.

Not claimed: a listening test (the mark is inaudible by construction at -20 dB and in the 2.5-5.5 kHz
band, but no ABX test was run), and the live AP path until a provider runs 0.3.86 (§9/§10 of the
checklist).

## 5. Detection

```
POST /v1/provenance/image   { image } → { verified, job_id|null, gpn_version, created_at? }
POST /v1/provenance/audio   { audio } → same
```

- `verified: false` must never be presented as "not ours, therefore fake" — it means *the mark could
  not be read*, which is also what a cropped or re-encoded file produces.
- A public verifier is what makes the mark socially useful: anyone can check a suspect image without
  asking us.

**Status (0.3.86): implemented.** Both routes are exempt from the caller token (a verifier that
requires our key is not public), read-only, capped at 8 MiB decoded, admit at most two verifier
processes at once (429 beyond that, so an anonymous route is not a free CPU sink), and answer
**503 with an explicit reason** when the helper is not installed — never `verified:false`, which a
reader would take as evidence about the file. The caller's bytes go to a private temp file that is
removed before the response; the response carries a job id, never an address. Image answers take
~3 s (unmarked) to ~10 s (verified, full resync search); audio is ~1 s.

## 6. The questions that are yours, not mine

1. **Disclosure.** A watermark that identifies the requester must be disclosed in the API docs and
   the terms — silently embedding user-identifying data is not acceptable, even hashed. My
   recommendation: disclose that every artifact carries a mark with a job id, and that identity
   resolution is limited to abuse/legal process.
2. **Who can resolve job → user?** Options: (a) nobody but the admin; (b) the requester only;
   (c) a documented legal-process path. This determines whether we store the mapping at all.
3. **Retention.** Audio currently promises *no retention of the reference clip*. Job records are
   different from clips, but the audio 16-bit table needs months of job history. Is that acceptable,
   and for how long?
4. **Opt-out.** Do we ever allow `watermark: false`? An opt-out destroys the assurance for everyone
   else; my view is no opt-out, but the answer must be explicit before it is built.

## 7. Acceptance (first build)

1. An image generated through the AP carries a mark that decodes to its **own** job id after
   crop-to-70% + resize + JPEG Q80; a different image does not decode to that id.
2. An MP3 from `/v1/audio/speech` decodes to its tag after an MP3 re-encode at 128 kbps and after
   10% truncation.
3. Detection endpoint returns `verified:true, job_id` for both; `verified:false` for an unmarked file
   and for a mark cropped away — and the wording never claims the file is not GPN's.
4. Every artifact written by the provider carries the mark **by construction** — a code path that
   publishes an unmarked artifact fails a test.
5. The registry lookup is covered by a test that proves an unauthenticated caller cannot resolve a
   job id to an address.

---

## 8. PURPOSE (owner, 2026-11-27 20:31): accountability against misuse

The mark is not a brand badge. Its purpose is **GPN's protection**: when someone uses the network for
something unlawful or harmful, the artifact and the job record must be able to answer *"who asked for
this, on which machine, at what time"* — for us, for a provider facing a complaint, and for lawful
process.

That changes two things above:

1. **Identity resolution must exist and be usable under process** (§6 question 2 resolves to: a
   documented abuse/legal path, plus admin access for triage). A mark nobody can resolve protects
   nobody.
2. **Retention must be long enough to be useful.** A registry that forgets after 30 days cannot answer
   a complaint filed in month two. The audio 16-bit table (§4) needs at least the retention window we
   commit to publicly.

### 8.1 What accountability actually requires

| Requirement | Why |
|---|---|
| job id in the artifact | links a leaked file to a request without asking us |
| registry: requester, provider, model, prompt hash, timestamp | the evidence package |
| **prompt hashes stored, prompts not** | a hash proves the prompt matched what was investigated without retaining text that may be unlawful to hold |
| a signed evidence export per job | the answer to a complaint must be verifiable, not a screenshot |
| an abuse intake path (report → verify → resolve → respond) | the mark is useless without a process around it |
| a stated deadline for responding | otherwise "we can trace it" is a claim, not a control |

### 8.2 What a watermark does *not* do here

Be explicit, because this is where products lie to themselves:

- **It does not prevent misuse.** It attributes it after the fact. Prevention needs policy at the
  API (rate limits, prompt filtering, account gating), not pixels.
- **It does not survive a determined abuser** — regeneration or re-encoding removes it. The
  **registry is the real control**: even a stripped image came from a job whose record we hold.
- **It does not make providers liable.** A provider serves a job it did not choose; the record points
  at the requester, and that distinction must be in the policy so operators are not blamed for a
  stranger's prompt.

### 8.3 The control that actually deters

Worth saying plainly: the deterrent is that **every request is attributable** — an account, a job id,
a provider, a timestamp, retained for the stated window, and answerable under process. The watermark
is how an artifact found in the wild is linked back to that record. Both are needed; neither is
sufficient.

---

## 9. OWNER DECISIONS (2026-11-27 20:33)

- **Retention: 12 months.** The job registry keeps `job_id → {requester, provider, model, prompt
  hash, created_at}` for one year — long enough to answer a complaint filed much later, and it sets
  the floor for the audio tag table (§4) and for what the docs may promise.
- **No abuse-response process until a policy exists.** Nobody answers a lawful request today, and
  **therefore we must not claim anywhere that we can.** Until a policy is written:

  - public docs say artifacts carry a mark with a job id, and that the mark can be verified;
  - public docs do **not** say "requests can be traced to a user" or "we cooperate with law
    enforcement" — both would be untrue today;
  - the registry is readable only by the admin, for triage, and resolution of an id to an address is
    never exposed by an API.

A promise of traceability with no one to answer it is worse than silence: it invites reliance we
cannot honour. The mark and the registry can be built now; the *claim* waits for the policy.
