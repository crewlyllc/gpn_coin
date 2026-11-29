#!/usr/bin/env python3
"""Row 301 — the audio provenance mark must survive the trip a listener takes.

Done-when, from GPN-LIST row 301: "an MP3 from /v1/audio/speech decodes to its
tag after a 128 kbps re-encode and after 10% truncation; a clip whose tag
cannot be recovered is not published."

So this test asserts behaviour, not the existence of a function:

  * a marked clip decodes to its own tag (clean, 5 s and 8 s)
  * ... after a real 128 kbps MP3 encode/decode
  * ... after a further 10% truncation (tail cut)
  * an unmarked clip never reports a tag (false accepts are the failure that
    makes a watermark worse than none)
  * two different tags do not cross-decode
  * the 16-bit tag table persists, rolls over, is 0600, and a lookup maps the
    tag back to the job id it was assigned to

Red first: with gpn-agent/gpn_audio_mark.py absent this file fails at import
(`ModuleNotFoundError`), which is the shape the image mark test used too.
"""
import json
import os
import stat
import sys
import tempfile

import numpy as np

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.join(ROOT, "gpn-agent"))

import gpn_audio_mark as am  # noqa: E402

try:
    import lameenc
except ImportError:  # pragma: no cover - CI installs it
    lameenc = None
import soundfile as sf  # noqa: E402

FAILS = []


def check(cond, msg):
    if cond:
        print(f"  ok   {msg}")
    else:
        print(f"  FAIL {msg}")
        FAILS.append(msg)


def speech(dur, seed, sr=24000):
    r = np.random.default_rng(seed)
    t = np.arange(int(sr * dur)) / float(sr)
    x = sum(
        np.sin(2 * np.pi * f * t + p)
        for f, p in [(150, 0), (260, 1), (520, 2), (900, 3), (1800, 4)]
    )
    x = x / 5.0 * (0.4 + 0.6 * np.abs(np.sin(2 * np.pi * 0.5 * t)))
    x += 0.02 * r.standard_normal(len(t))
    return x.astype(np.float32)


def mp3_128k(x, sr):
    """A real 128 kbps MP3 encode + decode — the trip a listener's player makes."""
    if lameenc is None:
        raise RuntimeError("lameenc is not installed; CI installs it (see ci.yml)")
    pcm = (np.clip(x, -1, 1) * 32767).astype(np.int16)
    enc = lameenc.Encoder()
    enc.set_bit_rate(128)
    enc.set_in_sample_rate(int(sr))
    enc.set_channels(1)
    enc.set_quality(2)
    data = bytes(enc.encode(pcm.tobytes()) + enc.flush())
    path = tempfile.mktemp(suffix=".mp3")
    with open(path, "wb") as f:
        f.write(data)
    try:
        out, got_sr = sf.read(path, dtype="float32")
    finally:
        os.unlink(path)
    return out, int(got_sr), len(data)


def main():
    print("clean round trip (5 s and 8 s, six clips each)")
    for dur in (5.0, 8.0):
        ok = 0
        total = 0
        for seed in range(6):
            tag = 0x3100 + seed * 11
            x = speech(dur, seed)
            marked, _ = am.embed(x, 24000, tag)
            got = am.decode(marked, 24000)
            total += 1
            if got and got["tag"] == tag:
                ok += 1
            else:
                print(f"    dur={dur} seed={seed} tag={tag:#06x} got={got}")
        check(ok == total, f"{dur:.0f}s clean: {ok}/{total} clips decode to their tag")

    print("128 kbps MP3 re-encode, then 10% truncation")
    mp3_ok = 0
    trunc_ok = 0
    total = 0
    for seed in range(6):
        tag = 0x3200 + seed * 7
        x = speech(8.0, 50 + seed)
        marked, _ = am.embed(x, 24000, tag)
        decoded, sr, size = mp3_128k(marked, 24000)
        kbps = size * 8 / 8.0 / 1000.0
        got = am.decode(decoded, sr)
        got_trunc = am.decode(decoded[: int(len(decoded) * 0.9)], sr)
        total += 1
        if got and got["tag"] == tag:
            mp3_ok += 1
        else:
            print(f"    mp3 seed={seed} tag={tag:#06x} got={got} ({kbps:.0f} kbps)")
        if got_trunc and got_trunc["tag"] == tag:
            trunc_ok += 1
        else:
            print(f"    trunc seed={seed} tag={tag:#06x} got={got_trunc}")
    check(mp3_ok == total, f"128 kbps MP3: {mp3_ok}/{total} decode to their tag")
    check(trunc_ok == total, f"MP3 + 10% truncation: {trunc_ok}/{total} decode to their tag")

    print("unmarked clips must not decode (a false accept is the dangerous failure)")
    false_accepts = 0
    for seed in range(15):
        if am.decode(speech(8.0, 200 + seed), 24000) is not None:
            false_accepts += 1
    check(false_accepts == 0, f"unmarked: {false_accepts}/15 false accepts")

    print("two tags must not cross-decode")
    a, _ = am.embed(speech(6.0, 7), 24000, 0x1111)
    b, _ = am.embed(speech(6.0, 7), 24000, 0x2222)
    ga = am.decode(a, 24000)
    gb = am.decode(b, 24000)
    check(ga is not None and ga["tag"] == 0x1111, "clip A decodes to tag A")
    check(gb is not None and gb["tag"] == 0x2222, "clip B decodes to tag B")

    print("other sample rates (16 kHz voice engines, and 48 kHz containers)")
    for sr in (16000, 48000):
        tag = 0x3333
        marked, _ = am.embed(speech(6.0, 9, sr=sr), sr, tag)
        got = am.decode(marked, sr)
        check(got is not None and got["tag"] == tag, f"{sr} Hz clip decodes to its tag")

    print("rolling tag table (16-bit tag -> job id, design section 4)")
    tmp = tempfile.mkdtemp()
    path = os.path.join(tmp, "audio-tags.json")
    t = am.AudioTagTable(path)
    tag = t.assign(9001, epoch="2026-11")
    check(0 <= tag <= 0xFFFF, f"assigned tag {tag} fits 16 bits")
    check(t.lookup(tag)["job_id"] == 9001, "lookup maps the tag back to job 9001")
    t2 = am.AudioTagTable(path)
    check(t2.lookup(tag)["job_id"] == 9001, "the table persists across a reload")
    check(stat.S_IMODE(os.stat(path).st_mode) == 0o600, "tag table is mode 0600")
    small = am.AudioTagTable(os.path.join(tmp, "small.json"), capacity=4)
    ids = [small.assign(100 + i) for i in range(4)]
    check(len(small._entries) == 4, "capacity is honoured")
    new_tag = small.assign(200)
    check(small.lookup(new_tag)["job_id"] == 200, "a wrapped tag names the newest job")
    check(len(small._entries) <= 4, "wrapping trims instead of growing without bound")

    print("verifier refuses an unreadable file")
    bad = os.path.join(tmp, "silence.wav")
    sf.write(bad, np.zeros(24000 * 3, dtype=np.float32), 24000)
    out = am.verify_file(bad)
    check(out["ok"] is False, "verify on an unmarked file says the mark could not be read")
    check("not ours" not in json.dumps(out), "verify never claims 'not ours'")

    print("gpn_audio.py publishes only a clip whose tag reads back")
    audio_env = dict(os.environ)
    audio_env["GPN_AUDIO_TAG_TABLE"] = os.path.join(tmp, "gpn-audio-tags.json")
    os.environ.update(audio_env)
    import types

    class FakeTTS:
        def __init__(self, *_a, **_k):
            pass

        def to(self, _device):
            return self

        def tts(self, text, speaker_wav, language):  # noqa: ARG002
            return speech(5.0, 21)

    fake = types.ModuleType("TTS")
    fake.api = types.ModuleType("TTS.api")
    fake.api.TTS = FakeTTS
    sys.modules["TTS"] = fake
    sys.modules["TTS.api"] = fake.api

    import gpn_audio

    ref = os.path.join(tmp, "ref.wav")
    sf.write(ref, speech(5.0, 22), 24000)
    req = {
        "kind": "audio",
        "text": "hello",
        "speaker_wav": ref,
        "consent": True,
        "job_id": 4321,
        "output": os.path.join(tmp, "chan_4321.mp3"),
        "delete_reference": False,
    }
    path, media, secs, sr, prov = gpn_audio.gen_audio(req)
    check(prov["ok"] is True and prov["job_id"] == 4321, "gen_audio reports a verified mark")
    check(media == "audio/mpeg" and secs > 4.0, "gen_audio still returns the clip and seconds")
    back, back_sr = am.read_audio(path)
    got = am.decode(back, back_sr)
    check(got is not None and got["tag"] == prov["tag"],
          "the published MP3 decodes to the tag gen_audio reported")
    check(am.AudioTagTable().lookup(prov["tag"])["job_id"] == 4321,
          "the tag table names job 4321")

    # Refuse path: if the mark cannot be read back, no file may be left behind.
    real_embed = am.embed
    am.embed = lambda x, sr, tag, amplitude=0.0: (np.zeros_like(x), 0.0)
    req2 = dict(req, job_id=4322, output=os.path.join(tmp, "chan_4322.mp3"))
    ref2 = os.path.join(tmp, "ref2.wav")
    sf.write(ref2, speech(5.0, 23), 24000)
    req2["speaker_wav"] = ref2
    refused = False
    try:
        gpn_audio.gen_audio(req2)
    except gpn_audio.Refused as e:
        refused = "could not be read back" in str(e)
    finally:
        am.embed = real_embed
    check(refused, "an unreadable mark is refused with a cause a caller can act on")
    check(not os.path.exists(req2["output"]), "a refused clip leaves no file on disk")

    print("MP3 encode helper used", "lameenc" if lameenc else "MISSING")
    if FAILS:
        print(f"\nFAIL: {len(FAILS)} problem(s)")
        for f in FAILS:
            print(f"  - {f}")
        return 1
    print("\nPASS: every audio-mark check held")
    return 0


if __name__ == "__main__":
    sys.exit(main())
