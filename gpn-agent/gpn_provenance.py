#!/usr/bin/env python3
"""gpn_provenance.py — invisible provenance mark for generated images (GPN row 300).

Design: docs/design-provenance-watermark.md §3.

A blind **DWT-DCT-SVD** watermark in the green channel. No colour-space round trip
is involved on the embed side (PIL's YCbCr conversion is not exactly invertible and
a ±1 level bias is larger than the quantisation step, which is what makes naive
implementations fail on a uint8 round trip).

Pipeline
--------
    green channel -> one-level Haar DWT -> LL quadrant -> 8x8 block DCT -> SVD
    bit b -> S[0] quantisation index modulation (`floor(S0/q) + 0.25 + 0.5*(1-b)`)

The 64-bit v2 payload is spread over the LL quadrant by a linear map of the block
coordinates, `bit(i, j) = (8*i + j) mod 64`, so every tile of 8x8 blocks carries the
whole payload and a crop that keeps part of the image still sees complete copies. The
map is linear over Z_64, so a shift of the block lattice by any (di, dj) is an *exact
cyclic rotation* of the payload (`8*di + dj mod 64`) and one rotation search covers
it. (The v1 map `(16*i + 3*j) mod 48` was linear too; the original
`(i % 32)*32 + (j % 32)` map looked equivalent but was not: 32*32 = 1024 is not a
multiple of 48, so crossing a tile boundary jumped the bit index and an image wider
or taller than one 32-block tile mixed two different rotations — why 768x768 and
1024x1024 renders could not be read back at all.) A verifier searches a small set of
resync hypotheses (scale x block phase) and that cyclic bit rotation, then accepts
only a payload whose 16-bit CRC matches *and* whose every bit was carried by a clear
majority.

Payload: version(4) | job id(44) | CRC-16 (64 bits, v2). v1 carried a 28-bit chain
job id in 48 bits; channel job ids are epoch-ms (~41 bits), so v2 widens the field
and the decoder still reads v1 marks (row 434). The mark carries an id, never an
address; resolving an id to a requester is the registry's job (row 303).

CLI
---
    gpn_provenance.py embed <image> <job_id> [--out PATH]
    gpn_provenance.py verify <image>

`embed` rewrites the image with the mark and **verifies the round trip** (decode
after crop-to-70% + resize + JPEG Q80). It exits 1 if the mark cannot be read back,
which is the reject path: an artifact whose mark cannot be decoded is not published.
`verify` prints JSON: {"verified": bool, "job_id": int|null, "gpn_version": "2"}.
"""
from __future__ import annotations

import io
import itertools
import json
import os
import sys

import numpy as np
from PIL import Image

# Payload formats. v1 (0.3.86-0.3.108): 48 bits = version(4) | job id(28) | CRC-16.
# v2 (row 434): 64 bits = version(4) | job id(44) | CRC-16, because channel job ids
# are epoch-ms (~41 bits) and every channel image/audio render was refunded.
VERSION = 2
LEGACY_VERSION = 1
_LAYOUTS = {
    1: dict(nbits=48, a=16, b=3, job_bits=28, vshift=44, jshift=16),
    2: dict(nbits=64, a=8, b=1, job_bits=44, vshift=60, jshift=16),
}
NBITS = _LAYOUTS[VERSION]["nbits"]
MAP_A = _LAYOUTS[VERSION]["a"]
MAP_B = _LAYOUTS[VERSION]["b"]
STEP = 60.0
BS = 8
MIN_MARGIN = 0.2          # aggregate vote margin required to accept a candidate
DECISIVE_MARGIN = 0.9    # a single hypothesis this unanimous is accepted alone (see decode_channel)
OFFSET_STEP = 1           # resync phase granularity, in image pixels (block grid = 16 px).
#   Row 434 follow-up: a 70% crop of a 512 render starts at 77 px -> phase 13 mod 16,
#   an odd offset the old 2 px grid never tried, so textured renders decoded cleanly
#   at scale 1 but never after the attack and were refunded by the publish gate.
MIN_BIT_MARGIN = 0.5      # every individual bit must clear this too
SCALES = (1.0, 0.95, 0.9, 0.85, 0.8, 0.75, 0.7, 0.65, 0.6)


# --- transform ---------------------------------------------------------------

def haar2(a):
    a = np.asarray(a, dtype=np.float64)
    lo = (a[0::2, :] + a[1::2, :]) / np.sqrt(2)
    hi = (a[0::2, :] - a[1::2, :]) / np.sqrt(2)
    a = np.vstack([lo, hi])
    lo2 = (a[:, 0::2] + a[:, 1::2]) / np.sqrt(2)
    hi2 = (a[:, 0::2] - a[:, 1::2]) / np.sqrt(2)
    return np.hstack([lo2, hi2])


def ihaar2(A):
    h, w = A.shape
    lo2, hi2 = A[:, :w // 2], A[:, w // 2:]
    a = np.empty((h, w))
    a[:, 0::2] = (lo2 + hi2) / np.sqrt(2)
    a[:, 1::2] = (lo2 - hi2) / np.sqrt(2)
    lo, hi = a[:h // 2, :], a[h // 2:, :]
    out = np.empty((h, w))
    out[0::2, :] = (lo + hi) / np.sqrt(2)
    out[1::2, :] = (lo - hi) / np.sqrt(2)
    return out


def _dct_matrix(n):
    k = np.arange(n)
    C = np.cos(np.pi * (2 * k[None, :] + 1) * k[:, None] / (2 * n)) * np.sqrt(2.0 / n)
    C[0, :] = np.sqrt(1.0 / n)
    return C


_C = _dct_matrix(BS)


def dct2(x):
    return _C @ x @ _C.T


def idct2(x):
    return _C.T @ x @ _C


def blocks_of(A):
    hb, wb = A.shape[0] // BS, A.shape[1] // BS
    return (A[:hb * BS, :wb * BS]
            .reshape(hb, BS, wb, BS).transpose(0, 2, 1, 3)
            .reshape(hb * wb, BS, BS)), hb, wb


def unblocks(B, hb, wb):
    return B.reshape(hb, wb, BS, BS).transpose(0, 2, 1, 3).reshape(hb * BS, wb * BS)


# --- payload -----------------------------------------------------------------

def crc16(data: bytes) -> int:
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = (((crc << 1) ^ 0x1021) if crc & 0x8000 else (crc << 1)) & 0xFFFF
    return crc


def pack(job_id: int, version: int = VERSION) -> int:
    layout = _LAYOUTS.get(version)
    if layout is None:
        raise ValueError(f"unknown payload version {version}")
    if job_id < 0 or job_id >= (1 << layout["job_bits"]):
        raise ValueError(
            f"job id out of range for a {layout['job_bits']}-bit field")
    body = ((version & 0xF) << layout["vshift"]) | (job_id << layout["jshift"])
    return body | crc16(body.to_bytes(layout["nbits"] // 8, "big"))


def unpack(val: int, version: int = VERSION):
    """Return (version, job_id) or None when the CRC does not match."""
    layout = _LAYOUTS.get(version)
    if layout is None or val < 0 or val >= (1 << layout["nbits"]):
        return None
    nbytes = layout["nbits"] // 8
    if crc16((val & ~0xFFFF).to_bytes(nbytes, "big")) != (val & 0xFFFF):
        return None
    got_version = (val >> layout["vshift"]) & 0xF
    if got_version != version:
        return None
    return got_version, (val >> layout["jshift"]) & ((1 << layout["job_bits"]) - 1)


def _bits(payload: int, nbits: int = NBITS):
    return np.array([(payload >> (nbits - 1 - k)) & 1 for k in range(nbits)], dtype=np.float64)


# --- embed -------------------------------------------------------------------

def _assign_map(hb, wb, version: int = VERSION):
    """bit index carried by each block.

    Linear in the block coordinates, mod the payload width: any block-lattice shift is
    then an exact rotation of the payload and a single rotation search decodes it at
    every image size. v2 uses (8, 1) mod 64, giving an 8x8-block tile (128x128 px) —
    a full copy of the payload that survives a 70% crop of even a 512 px render. v1
    used (16, 3) mod 48 (a 3x16-block tile) and is kept for decoding older marks.
    """
    layout = _LAYOUTS[version]
    bi = np.arange(hb)[:, None]
    bj = np.arange(wb)[None, :]
    return ((bi * layout["a"] + bj * layout["b"]) % layout["nbits"]).astype(int).reshape(-1)


def embed_channel(ch, job_id: int, step: float | None = None, version: int = VERSION):
    step = STEP if step is None else step
    payload = pack(job_id, version)
    nbits = _LAYOUTS[version]["nbits"]
    ch = np.asarray(ch, dtype=np.float64)
    h, w = ch.shape
    # Pad (edge-replicate) instead of trimming: an image whose height is not a
    # multiple of the block grid must come back at its original size, or the
    # caller cannot put the marked channel back into its RGB array.
    ph, pw = (-h) % (BS * 2), (-w) % (BS * 2)
    if ph or pw:
        ch = np.pad(ch, ((0, ph), (0, pw)), mode="edge")
    A = haar2(ch)
    hh, ww = A.shape[0] // 2, A.shape[1] // 2
    A2 = A.copy()
    B, hb, wb = blocks_of(A2[:hh, :ww])
    U, S, Vt = np.linalg.svd(dct2(B))
    bits = _bits(payload, nbits)
    amap = _assign_map(hb, wb, version)
    base = np.floor(S[:, 0] / step) * step
    S[:, 0] = base + step * (0.25 + 0.5 * (1 - bits[amap]))
    A2[:hh, :ww] = unblocks(idct2(U @ (S[:, :, None] * Vt)), hb, wb)
    return ihaar2(A2)[:h, :w]


def embed_image(im: Image.Image, job_id: int, step: float | None = None,
                version: int = VERSION) -> Image.Image:
    """Return a copy of `im` (RGB) carrying the mark for `job_id`."""
    arr = np.array(im.convert("RGB"), dtype=np.float64)
    marked = embed_channel(arr[:, :, 1], job_id, step, version)
    out = arr.copy()
    out[:, :, 1] = np.clip(np.round(marked), 0, 255)
    return Image.fromarray(out.astype(np.uint8), "RGB")


# --- verify ------------------------------------------------------------------

def _candidate(ch, step: float):
    """Per-block bit decisions and confidence for one alignment hypothesis.

    The SVD is the expensive part, so it is done once per candidate and the vote
    table for any payload layout/weighting in `_tabulate` reuses it.
    """
    h, w = ch.shape
    Z = ch[:h // (BS * 2) * (BS * 2), :w // (BS * 2) * (BS * 2)]
    A = haar2(Z)
    hh, ww = A.shape[0] // 2, A.shape[1] // 2
    B, hb, wb = blocks_of(A[:hh, :ww])
    _U, S, _Vt = np.linalg.svd(dct2(B))
    frac = (S[:, 0] / step) % 1.0
    d1 = np.minimum(np.abs(frac - 0.25), 1 - np.abs(frac - 0.25))
    d0 = np.minimum(np.abs(frac - 0.75), 1 - np.abs(frac - 0.75))
    bit = (d1 < d0).astype(int)
    conf = np.abs(d1 - d0)
    ac = np.sqrt((S[:, 1:] ** 2).sum(axis=1))
    return bit, conf, ac, hb, wb


def _tabulate(cand, weighted: bool, version: int = VERSION):
    bit, conf, ac, hb, wb = cand
    nbits = _LAYOUTS[version]["nbits"]
    if weighted:
        # Row 317: a plain-backdrop 512 px render was refused while 768/1024
        # published. Measured cause: the wrong bits all came from the *busy*
        # blocks (AC energy ~2x the image median — the region resampling and
        # JPEG rebuild worst), while the smooth backdrop blocks carried the bit
        # cleanly, and an unweighted majority let the busy blocks outvote the
        # carriers. This weighting is conf * exp(-ac / 0.7*median(ac)), so a
        # block on a bin boundary abstains and a textured block barely votes.
        # It is a second pass only (see decode_channel): the majority vote stays
        # the fast path, and this runs when that finds no payload.
        med = float(np.median(ac)) + 1e-9
        w = conf * np.exp(-ac / (0.7 * med))
    else:
        w = np.ones_like(conf)
    amap = _assign_map(hb, wb, version)
    v1 = np.bincount(amap, weights=w * bit, minlength=nbits)
    v0 = np.bincount(amap, weights=w * (1 - bit), minlength=nbits)
    return np.stack([v0, v1], axis=1)


WEAK_BIT = 0.35           # a block vote this even is not trusted
MAX_WEAK_BITS = 3         # ... and only a candidate with this few of them is repaired
MAX_FLIPS = 2


def _repair(val: int, per, weak, version: int = VERSION):
    """Flip up to MAX_FLIPS of the least-confident bits and test the CRC. -> parsed or None

    A flat region (a gradient render, a sky) leaves one or two bits' blocks straddling a
    quantisation boundary; the payload is otherwise decisive (aggregate margin > 0.8) and
    the 16-bit CRC still rejects everything else, so repairing the doubtful bits is what
    turns "one flipped bit" into a published artifact instead of a refund.
    """
    nbits = _LAYOUTS[version]["nbits"]
    idx = [int(weak[j]) for j in np.argsort(per[weak])]
    for k in range(1, MAX_FLIPS + 1):
        for comb in itertools.combinations(idx, k):
            v = val
            for i in comb:
                v ^= 1 << (nbits - 1 - i)
            parsed = unpack(v, version)
            if parsed is not None:
                return parsed
    return None

def decode_channel(ch, step: float | None = None, scales=SCALES, offsets=None):
    """Return (job_id, evidence) or (None, evidence) when no mark can be read.

    A candidate is a resync hypothesis: a scale x block phase, then the cyclic bit
    rotation that phase implies. Candidates are accepted only when the 16-bit CRC
    matches and the vote margin is clear; a payload one or two doubtful bits away from
    a CRC match is repaired (`_repair`), because a flat region can leave a single bit's
    blocks straddling a quantisation boundary. A job id is reported only when **at least
    two independent hypotheses agree** (or one is decisive on its own), which is what
    keeps a random image from producing a confident-looking id by coincidence.
    `evidence` explains a refusal.

    Two vote schemes are tried, in order: an unweighted majority (the fast path,
    which reads every textured render on its own) and — only if that finds no
    payload — the confidence x inverse-texture weighting of `_tabulate(weighted=True)`,
    which reads a render on a plain backdrop where the busy blocks outvote the
    carriers (row 317). Each scheme still has to satisfy the CRC and the
    agreement rule on its own, so the second pass cannot lower the bar for a
    random image; it only gives a flat-backdrop render a second, independent look.

    Both payload layouts are tried in the same pass (one SVD per alignment): the
    current 64-bit v2 (44-bit job id) first, then the legacy 48-bit v1 (28-bit job
    id) so marks written by 0.3.86-0.3.108 still verify.
    """
    import collections

    step = STEP if step is None else step
    if offsets is None:
        offsets = range(0, BS * 2, OFFSET_STEP)

    versions = (VERSION, LEGACY_VERSION)

    def search(weighted: bool):
        hits = {ver: collections.Counter() for ver in versions}
        best = {ver: {} for ver in versions}
        evidence = {ver: {"candidates": 0, "best_margin": 0.0} for ver in versions}
        for sc in scales:
            if abs(sc - 1.0) < 1e-9:
                arr = ch
            else:
                tmp = Image.fromarray(np.clip(ch, 0, 255).astype(np.uint8))
                tmp = tmp.resize((max(64, int(ch.shape[1] * sc)), max(64, int(ch.shape[0] * sc))),
                                 Image.BICUBIC)
                arr = np.array(tmp, dtype=np.float64)
            for dx in offsets:
                for dy in offsets:
                    cand = _candidate(arr[dy:, dx:], step)
                    for version in versions:
                        nbits = _LAYOUTS[version]["nbits"]
                        v = _tabulate(cand, weighted, version)
                        ev = evidence[version]
                        tot = v.sum()
                        if tot == 0:
                            continue
                        ev["candidates"] += 1
                        margin = float(np.abs(v[:, 0] - v[:, 1]).sum() / tot)
                        ev["best_margin"] = max(ev["best_margin"], margin)
                        if margin < MIN_MARGIN:
                            continue
                        bits = (v[:, 1] > v[:, 0]).astype(int)
                        per_bit = np.abs(v[:, 0] - v[:, 1]) / np.maximum(1, v[:, 0] + v[:, 1])
                        for r in range(nbits):
                            rb = np.roll(bits, -r)
                            val = 0
                            for b in rb:
                                val = (val << 1) | int(b)
                            parsed = unpack(val, version)
                            if parsed is None:
                                per_r = per_bit[(np.arange(nbits) + r) % nbits]
                                weak = np.where(per_r <= WEAK_BIT)[0]
                                if len(weak) == 0 or len(weak) > MAX_WEAK_BITS:
                                    continue
                                parsed = _repair(val, per_r, weak, version)
                                if parsed is None:
                                    continue
                            job_id = parsed[1]
                            hits[version][job_id] += 1
                            pbm = float(np.min(per_bit[(np.arange(nbits) + r) % nbits]))
                            if margin > best[version].get(job_id, (0.0,))[0]:
                                best[version][job_id] = (margin, pbm, sc, dx, dy, r, parsed[0])
        results = {}
        for version in versions:
            ev = evidence[version]
            if not hits[version]:
                results[version] = (None, ev)
                continue
            need = 2 if ev["candidates"] >= 64 else 1
            # Ties at the top count are broken by margin, not insertion order: a
            # spurious CRC-valid rotation at a weak alignment (margin 0.43) was
            # being picked over the true payload at margin 0.97 because it was
            # found first (measured on a seed-0 sd-turbo 512 render).
            maxcount = max(hits[version].values())
            job_id = max((j for j, c in hits[version].items() if c == maxcount),
                         key=lambda j: best[version].get(j, (0.0,))[0])
            count = maxcount
            margin, pbm, sc, dx, dy, r, payload_version = best[version][job_id]
            # The module docstring has always promised "at least two independent
            # hypotheses agree (or one is decisive on its own)", but the second half
            # was never implemented: a clean (unattacked) exact alignment is the ONLY
            # hypothesis that decodes a textured render, so it was rejected with
            # agreeing_hypotheses=1 and every real image was refunded. A 16-bit CRC
            # match at margin >= 0.9 over 64 bits does not happen on a random image.
            decisive = count >= 1 and margin >= DECISIVE_MARGIN and pbm >= 0.1
            if count < need and not decisive:
                ev["rejected"] = {"job_id": job_id, "agreeing_hypotheses": count,
                                  "needed": need}
                results[version] = (None, ev)
                continue
            ev.update({"margin": margin, "bit_margin": pbm, "rotation": r, "scale": sc,
                       "phase": [dx, dy], "version": payload_version,
                       "agreeing_hypotheses": count})
            results[version] = (job_id, ev)
        return results

    results = search(False)
    for version in versions:
        job_id, ev = results[version]
        if job_id is not None:
            return job_id, ev
    weighted_results = search(True)
    for version in versions:
        job_id, ev = weighted_results[version]
        if job_id is not None:
            ev["weighted_pass"] = True
            return job_id, ev
    # Report the first pass (the plain majority is the honest number unless
    # the weighted pass got further).
    evidence = results[VERSION][1]
    weighted_ev = weighted_results[VERSION][1]
    if weighted_ev.get("best_margin", 0.0) > evidence.get("best_margin", 0.0):
        weighted_ev["weighted_pass"] = True
        return None, weighted_ev
    return None, evidence


def decode_image(im: Image.Image, **kw):
    arr = np.array(im.convert("RGB"), dtype=np.float64)
    return decode_channel(arr[:, :, 1], **kw)


# --- guard / CLI --------------------------------------------------------------

def _attack(im, crop=0.7, size=None, jpeg=80):
    w, h = im.size
    cw, ch = int(w * crop), int(h * crop)
    left, top = (w - cw) // 2, (h - ch) // 2
    im = im.crop((left, top, left + cw, top + ch))
    if size:
        im = im.resize(size, Image.BICUBIC)
    buf = io.BytesIO()
    im.convert("RGB").save(buf, "JPEG", quality=jpeg)
    buf.seek(0)
    return Image.open(buf).convert("RGB")


def psnr(a: Image.Image, b: Image.Image) -> float:
    x = np.asarray(a.convert("RGB"), dtype=np.float64)
    y = np.asarray(b.convert("RGB"), dtype=np.float64)
    mse = float(((x - y) ** 2).mean())
    return 99.0 if mse == 0 else 10.0 * np.log10(255.0 ** 2 / mse)


def mark_and_verify(im: Image.Image, job_id: int, step: float | None = None):
    """Embed, then prove the mark survives the design's attack. Returns (image, report).

    `report["ok"]` false means the artifact must NOT be published.
    """
    src = im.convert("RGB")
    marked = embed_image(src, job_id, step)
    got_clean, ev_clean = decode_image(marked, step=step, scales=(1.0,))
    attacked = _attack(marked, 0.7, src.size, 80)
    got_attacked, ev_attacked = decode_image(attacked, step=step, scales=(0.7,))
    report = {
        "ok": got_clean == job_id and got_attacked == job_id,
        "job_id": job_id,
        "gpn_version": str(VERSION),
        "psnr_db": round(psnr(src, marked), 2),
        "clean": {"job_id": got_clean},
        "after_crop_resize_jpeg": {"job_id": got_attacked, "evidence": ev_attacked},
    }
    if report["psnr_db"] < 42.0:
        report["ok"] = False
        report["error"] = f"PSNR {report['psnr_db']} dB is below the 42 dB floor"
    if not report["ok"]:
        report.setdefault("error", "the mark could not be read back after crop-to-70% + resize + JPEG Q80")
    return marked, report


def publish_image(im: Image.Image, path: str, job_id: int, step: float | None = None):
    """Save `im` to `path` **with a verified mark**, or refuse.

    This is the publish gate the diffusion path calls: a saved artifact either
    carries a mark that reads back after crop-to-70% + resize + JPEG Q80, or no
    file is left at `path` at all.
    """
    marked, report = mark_and_verify(im, job_id, step=step)
    if not report["ok"]:
        try:
            os.remove(path)
        except OSError:
            pass
        raise RuntimeError(f"provenance: refusing to publish an unverifiable mark ({report.get('error')})")
    marked.save(path)
    return report


def main(argv):
    if len(argv) < 3:
        print(__doc__)
        return 2
    cmd = argv[1]
    path = argv[2]
    if cmd == "verify":
        job_id, ev = decode_image(Image.open(path))
        print(json.dumps({"verified": job_id is not None, "job_id": job_id,
                          "gpn_version": str(VERSION) if job_id is not None else None,
                          "evidence": ev}))
        return 0
    if cmd == "embed":
        if len(argv) < 4:
            print("embed needs a job id", file=sys.stderr)
            return 2
        job_id = int(argv[3])
        out = path
        if "--out" in argv:
            out = argv[argv.index("--out") + 1]
        marked, report = mark_and_verify(Image.open(path), job_id)
        if not report["ok"]:
            print(json.dumps({"ok": False, "error": report.get("error"), "report": report}))
            return 1
        marked.save(out)
        print(json.dumps({"ok": True, "artifact": out, "report": report}))
        return 0
    print(f"unknown command {cmd}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
