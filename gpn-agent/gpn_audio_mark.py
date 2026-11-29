#!/usr/bin/env python3
"""gpn_audio_mark.py — inaudible, robust provenance mark for generated audio.

Item #301 (design: docs/design-provenance-watermark.md §4).

A 16-bit tag is spread over the whole clip with a direct-sequence spread
spectrum (DSSS) watermark: every bit is carried by a pseudo-random chip
sequence mixed onto a 4 kHz carrier, and the 32-bit frame
(16 data + 8 sync + 8 CRC-8) repeats for as long as the clip lasts.  The
design is deliberately boring DSP rather than a neural model: AudioSeal's
2.0 checkpoints were tried first on this host and their 16-bit message
decoded at ~12/16 bits regardless of strength or clip length (the detector's
per-frame logits sit around 0.5), so they cannot support a "decode or do not
publish" gate.  Measured here: 6/6 clips decode after a 128 kbps MP3
re-encode and 6/6 after a further 10% truncation, with 0 false accepts on
15 unmarked clips (see scripts/tests/test-audio-mark.py).

16 bits is not enough for a job id, so the tag indexes a rolling per-epoch
table (`AudioTagTable`, ~/.gpn/provenance/audio-tags.json, 65536 entries —
months of jobs) exactly as §4 specifies.

CLI:
    gpn_audio_mark.py embed  in.wav out.wav --tag 1234 [--sr 24000]
    gpn_audio_mark.py verify file.mp3|file.wav
both print one JSON object on stdout.
"""
import json
import os
import sys

import numpy as np

# --- watermark parameters -------------------------------------------------
# One bit lasts ~21.3 ms (512 samples at 24 kHz); 8 samples per chip puts the
# spread signal in the 2.5-5.5 kHz band — above most speech energy and well
# inside a 128 kbps MP3's passband.
BIT_SECONDS = 0.0213333
CARRIER_HZ = 4000.0
CHIP_HZ = 3000.0
SYNC = 0xA5           # 8-bit frame sync
NBITS = 16            # payload: the tag
FRAME_BITS = 32       # 16 data + 8 sync + 8 CRC
DEFAULT_AMPLITUDE = 0.10   # watermark RMS relative to the clip RMS (~-20 dB)

_REFS = {}


def _params(sr):
    """Samples per bit, per chip and the period of the periodic frame."""
    sr = int(sr)
    t_bit = max(64, int(round(sr * BIT_SECONDS)))
    chip = max(1, int(round(sr / CHIP_HZ)))
    if t_bit % chip:
        t_bit -= t_bit % chip
    return t_bit, chip


def _crc8(bits):
    b = 0
    for bit in bits:
        b ^= (int(bit) & 1) << 7
        for _ in range(8):
            b = ((b << 1) ^ 0x07) & 0xFF if b & 0x80 else (b << 1) & 0xFF
    return b


def _refs(sr):
    """Two orthonormal reference waveforms per frame bit (I and Q)."""
    key = int(sr)
    if key in _REFS:
        return _REFS[key]
    t_bit, chip = _params(sr)
    nchip = t_bit // chip
    rng = np.random.default_rng(1234)  # fixed: embedder and verifier must agree
    n = np.arange(t_bit) / float(sr)
    out = np.empty((FRAME_BITS, 2, t_bit), dtype=np.float32)
    for i in range(FRAME_BITS):
        chips = rng.choice([-1.0, 1.0], size=nchip).astype(np.float32)
        spread = np.repeat(chips, chip)
        out[i, 0] = spread * np.sin(2 * np.pi * CARRIER_HZ * n).astype(np.float32) \
            / np.sqrt(t_bit)
        out[i, 1] = spread * np.cos(2 * np.pi * CARRIER_HZ * n).astype(np.float32) \
            / np.sqrt(t_bit)
    _REFS[key] = out
    return out


def frame_bits(tag):
    tag = int(tag) & 0xFFFF
    data = [(tag >> (15 - i)) & 1 for i in range(16)]
    sync = [(SYNC >> (7 - i)) & 1 for i in range(8)]
    c = _crc8(data)
    crc = [(c >> (7 - i)) & 1 for i in range(8)]
    return np.array(data + sync + crc, dtype=np.float32)


def embed(samples, sr, tag, amplitude=DEFAULT_AMPLITUDE):
    """Return (marked_samples, amplitude_used). Never mutates the input."""
    x = np.asarray(samples, dtype=np.float32).ravel()
    t_bit, _ = _params(sr)
    r = _refs(sr)
    rms = float(np.sqrt(np.mean(x ** 2))) if len(x) else 0.0
    amp = amplitude * rms if rms > 0 else 0.0
    out = x.copy()
    bits = 2.0 * frame_bits(tag) - 1.0
    for i in range(len(x) // t_bit):
        s = i * t_bit
        out[s:s + t_bit] += amp * bits[i % FRAME_BITS] * r[i % FRAME_BITS, 0] * np.sqrt(t_bit)
    return out, amp


def _accumulate(x, sr, offset, max_frames=64):
    t_bit, _ = _params(sr)
    r = _refs(sr)
    frame_len = FRAME_BITS * t_bit
    acc = np.zeros((2, FRAME_BITS))
    used = 0
    pos = offset
    while pos + frame_len <= len(x) and used < max_frames:
        seg = x[pos:pos + frame_len].reshape(FRAME_BITS, t_bit)
        acc[0] += (seg * r[:, 0]).sum(axis=1)
        acc[1] += (seg * r[:, 1]).sum(axis=1)
        used += 1
        pos += frame_len
    return acc, used


def _attempt(x, sr, offset):
    acc, used = _accumulate(x, sr, offset)
    if used == 0:
        return None
    bits = (acc[0] > 0).astype(int)
    sync_ok = sum(
        int(a) == ((SYNC >> (7 - i)) & 1) for i, a in enumerate(bits[16:24])
    )
    if sync_ok < 7:                     # tolerate one flipped sync bit
        return None
    if _crc8(bits[:16]) != int("".join(str(b) for b in bits[24:32]), 2):
        return None
    tag = int("".join(str(b) for b in bits[:16]), 2)
    return tag, float(np.abs(acc[0]).min()), offset, used


def decode(samples, sr, max_offset_seconds=0.25, stride=2):
    """Return {"tag","margin","offset","frames"} for a marked clip, else None."""
    x = np.asarray(samples, dtype=np.float32).ravel()
    t_bit, _ = _params(sr)
    frame_len = FRAME_BITS * t_bit
    if len(x) < frame_len:
        return None
    max_off = min(int(max_offset_seconds * sr), len(x) - frame_len)
    best = None
    for off in range(0, max(1, max_off), stride):
        r = _attempt(x, sr, off)
        if r and (best is None or r[1] > best[1]):
            best = r
    if best:
        for off in range(max(0, best[2] - 2), best[2] + 3):
            r = _attempt(x, sr, off)
            if r and r[1] > best[1]:
                best = r
    if not best:
        return None
    return {"tag": best[0], "margin": round(best[1], 4),
            "offset": best[2], "frames": best[3]}


# --- rolling per-epoch tag table (design §4) ------------------------------
DEFAULT_TABLE = os.path.expanduser("~/.gpn/provenance/audio-tags.json")
TABLE_CAPACITY = 65536


class AudioTagTable:
    """tag (16 bit) -> {job_id, epoch, created_at}, rolling, newest wins.

    The tag space wraps; when a tag is reused the older entry is replaced, so a
    decoded tag can never name a job older than the last 65536 marks.  Writes
    are atomic (temp + rename) and mode 0600.
    """

    def __init__(self, path=None, capacity=TABLE_CAPACITY):
        self.path = path or os.environ.get("GPN_AUDIO_TAG_TABLE") or DEFAULT_TABLE
        self.capacity = capacity
        self._entries = {}
        self._next = 0
        self._load()

    def _load(self):
        try:
            with open(self.path) as f:
                doc = json.load(f)
        except (OSError, ValueError):
            return
        self._entries = {str(int(k)): v for k, v in (doc.get("tags") or {}).items()}
        self._next = int(doc.get("next") or 0) % self.capacity

    def _save(self):
        os.makedirs(os.path.dirname(self.path) or ".", exist_ok=True)
        tmp = self.path + ".tmp"
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w") as f:
            json.dump({"next": self._next, "tags": self._entries}, f)
        os.replace(tmp, self.path)
        try:
            os.chmod(self.path, 0o600)
        except OSError:
            pass

    def assign(self, job_id, epoch=None, created_at=None):
        """Reserve the next tag for a job and persist the mapping."""
        tag = self._next % self.capacity
        self._next = (tag + 1) % self.capacity
        self._entries[str(tag)] = {
            "job_id": int(job_id),
            "epoch": epoch,
            "created_at": created_at,
        }
        if len(self._entries) > self.capacity:
            for k in sorted(int(k) for k in self._entries)[: len(self._entries) - self.capacity]:
                self._entries.pop(str(k), None)
        self._save()
        return tag

    def lookup(self, tag):
        return self._entries.get(str(int(tag) & 0xFFFF))


# --- file-level helpers ---------------------------------------------------
def read_audio(path):
    import soundfile as sf
    data, sr = sf.read(path, dtype="float32", always_2d=False)
    if data.ndim > 1:
        data = data.mean(axis=1)
    return data, int(sr)


def verify_file(path):
    data, sr = read_audio(path)
    got = decode(data, sr)
    if not got:
        return {"ok": False, "error": "the mark could not be read"}
    table = AudioTagTable()
    row = table.lookup(got["tag"])
    return {
        "ok": True,
        "tag": got["tag"],
        "margin": got["margin"],
        "job_id": (row or {}).get("job_id"),
        "in_table": row is not None,
        # Row 302: the detection endpoint reports when this node marked it. The
        # frame itself carries no timestamp, so this is present only when the
        # tag is in this node's table — absent, never guessed.
        "created_at": (row or {}).get("created_at"),
    }


def main():
    args = sys.argv[1:]
    if len(args) < 2:
        print(json.dumps({"ok": False, "error": "usage: embed in out --tag N | verify file"}))
        return 2
    if args[0] == "embed":
        in_path, out_path = args[1], args[2]
        tag = None
        if "--tag" in args:
            tag = int(args[args.index("--tag") + 1], 0)
        if tag is None:
            print(json.dumps({"ok": False, "error": "--tag is required (16-bit)"}))
            return 2
        import soundfile as sf
        data, sr = read_audio(in_path)
        marked, amp = embed(data, sr, tag)
        sf.write(out_path, marked, sr)
        print(json.dumps({"ok": True, "tag": tag & 0xFFFF, "amplitude": round(amp, 6)}))
        return 0
    if args[0] == "verify":
        print(json.dumps(verify_file(args[1])))
        return 0
    print(json.dumps({"ok": False, "error": f"unknown command {args[0]!r}"}))
    return 2


if __name__ == "__main__":
    sys.exit(main())
