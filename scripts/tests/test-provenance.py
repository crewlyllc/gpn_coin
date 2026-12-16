#!/usr/bin/env python3
"""Tests for gpn-agent/gpn_provenance.py (GPN row 300: invisible image provenance mark).

Runs with numpy + Pillow only (both are already in the diffusion helper's runtime).

    /usr/bin/python3 scripts/tests/test-provenance.py
"""
from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
from PIL import Image

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
MOD_PATH = REPO / "gpn-agent" / "gpn_provenance.py"


def load(name="gpn_provenance"):
    spec = importlib.util.spec_from_file_location(name, MOD_PATH)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


prov = load()


def synthetic(seed=0, size=512, kind="photo"):
    rng = np.random.default_rng(seed)
    yy, xx = np.mgrid[0:size, 0:size] / size
    if kind == "smooth":
        r = 128 + 60 * np.sin(6 * xx) + 40 * np.cos(4 * yy)
        g = 110 + 50 * np.cos(5 * yy) + 30 * np.sin(3 * xx * yy)
        b = 140 + 40 * np.sin(4 * xx + yy)
    elif kind == "gradient":
        # A flat background with a diagonal ramp and a soft vignette: what a
        # generated render of a sky or a wall looks like.
        ramp = 60 + 90 * (xx + yy) / 2
        vig = 40 * np.sqrt((xx - 0.5) ** 2 + (yy - 0.5) ** 2)
        r = ramp + vig
        g = ramp * 0.9 + vig
        b = ramp * 1.1 + vig
    else:
        base = 120 + 50 * np.sin(3 * xx) + 40 * np.cos(5 * yy)
        r = base + rng.normal(0, 12, (size, size))
        g = base * 0.95 + rng.normal(0, 12, (size, size))
        b = base * 1.05 + rng.normal(0, 12, (size, size))
    return Image.fromarray(np.clip(np.stack([r, g, b], -1), 0, 255).astype(np.uint8), "RGB")


def flat_backdrop_asset(size=512):
    """The render that actually failed (row 317): brand/x-idle-gpu-square.png on black."""
    path = REPO / "brand" / "x-idle-gpu-square.png"
    if not path.exists():
        raise unittest.SkipTest(f"{path} is not in this checkout")
    return Image.open(path).convert("RGB").resize((size, size), Image.LANCZOS)


class PayloadTest(unittest.TestCase):
    def test_pack_unpack_round_trip(self):
        for job in (0, 1, 123456789, (1 << 28) - 1):
            self.assertEqual(prov.unpack(prov.pack(job)), (prov.VERSION, job))

    def test_out_of_range_job_is_refused(self):
        with self.assertRaises(ValueError):
            prov.pack(1 << 44)

    def test_v1_layout_still_unpacks(self):
        """Marks written before row 434 (48-bit payload, 28-bit job id) still verify."""
        val = prov.pack(4242, version=1)
        self.assertEqual(prov.unpack(val, version=1), (1, 4242))
        self.assertIsNone(prov.unpack(val, version=2))

    def test_crc_rejects_a_corrupt_payload(self):
        val = prov.pack(4242)
        self.assertIsNotNone(prov.unpack(val))
        self.assertIsNone(prov.unpack(val ^ 0x0000_0000_0001))

    def test_channel_epoch_ms_job_id_round_trips(self):
        """Row 434: channel job ids are epoch-ms (~41 bits), not 28-bit counters.

        2026-12-16: every anonymous image render on the deployed AP was refunded with
        `ValueError: job id out of range for a 28-bit field` (job 1797409836069).
        The payload must carry a 41-bit channel job id through pack/unpack unchanged.
        """
        for job in (1797409836069, (1 << 41) - 1):
            with self.subTest(job=job):
                ver, got = prov.unpack(prov.pack(job))
                self.assertEqual(ver, prov.VERSION)
                self.assertEqual(got, job)


class ChannelJobIdTest(unittest.TestCase):
    """Row 434: a 41-bit channel job id survives the full embed/decode round trip,
    on both the image mark and the audio tag table."""

    def test_image_mark_round_trips_a_41_bit_channel_job_id(self):
        job = 1797409836069
        marked, report = prov.mark_and_verify(synthetic(seed=41), job)
        self.assertTrue(report["ok"], report)
        self.assertEqual(report["clean"]["job_id"], job)
        self.assertEqual(report["after_crop_resize_jpeg"]["job_id"], job)

    def test_a_textured_render_publishes_at_512(self):
        """Found live on 0.3.109 (row 434 follow-up): a real sd-turbo 512x512
        render was refunded with "the mark could not be read back after
        crop-to-70% + resize + JPEG Q80" — the v2 mark decoded cleanly at
        margin 1.0 but only one alignment hypothesis agreed (the rule demanded
        two), and the 0.7 crop's 13 px phase was not in the 2 px offset grid."""
        rng = np.random.default_rng(7)
        yy, xx = np.mgrid[0:512, 0:512] / 512
        base = 120 + 50 * (np.sin(3 * xx) + np.cos(5 * yy)
                           + np.sin(11 * xx * yy) + np.cos(17 * xx))
        arr = np.stack([base + rng.normal(0, 12, base.shape),
                        base * 0.95 + rng.normal(0, 12, base.shape),
                        base * 1.05 + rng.normal(0, 12, base.shape)], -1)
        im = Image.fromarray(np.clip(arr, 0, 255).astype(np.uint8), "RGB")
        job = 1797460554857
        marked, report = prov.mark_and_verify(im, job)
        self.assertTrue(report["ok"], report)
        self.assertEqual(prov.decode_image(marked)[0], job)

    def test_audio_tag_table_round_trips_a_41_bit_channel_job_id(self):
        import importlib.util

        spec = importlib.util.spec_from_file_location(
            "gpn_audio_mark", REPO / "gpn-agent" / "gpn_audio_mark.py")
        am = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(am)
        with tempfile.TemporaryDirectory() as td:
            table = am.AudioTagTable(path=str(Path(td) / "tags.json"))
            job = 1797409836069
            tag = table.assign(job)
            row = table.lookup(tag)
            self.assertIsNotNone(row)
            self.assertEqual(row["job_id"], job)

    def test_decoder_still_reads_a_v1_mark(self):
        """Older artifacts (48-bit payload, 28-bit job id) must keep verifying."""
        marked = prov.embed_image(synthetic(seed=51), 4242, version=1)
        got, ev = prov.decode_image(marked, scales=(1.0,))
        self.assertEqual(got, 4242, ev)
        self.assertEqual(ev.get("version"), 1)


class PayloadMapTest(unittest.TestCase):
    """The bit map must be linear, so a block-lattice shift is an exact rotation.

    The original map was `(i % 32)*32 + (j % 32) mod 48`; because 32*32 = 1024 is not a
    multiple of 48, crossing a tile boundary jumped the bit index by 16 and a shift was
    *not* a rotation. Any image larger than one tile then carried two rotations at once
    and could not be decoded (row 316: 768x768 and 1024x1024 refused).
    """

    def test_a_block_shift_is_an_exact_rotation(self):
        hb, wb = 40, 40
        base = prov._assign_map(hb, wb).reshape(hb, wb)
        for di, dj in ((1, 0), (0, 1), (9, 5), (31, 33), (44, 44)):
            shifted = prov._assign_map(hb + di, wb + dj).reshape(hb + di, wb + dj)[di:, dj:]
            expect = (base + prov.MAP_A * di + prov.MAP_B * dj) % prov.NBITS
            self.assertTrue(np.array_equal(shifted, expect), (di, dj))

    def test_repair_recovers_a_single_doubtful_bit(self):
        job = 987654
        bits = prov._bits(prov.pack(job)).astype(int)
        per = np.ones(prov.NBITS)
        per[29] = 0.25
        bits[29] ^= 1
        val = 0
        for b in bits:
            val = (val << 1) | int(b)
        self.assertIsNone(prov.unpack(val))
        self.assertEqual(prov._repair(val, per, np.where(per <= prov.WEAK_BIT)[0]), (prov.VERSION, job))


class EmbedTest(unittest.TestCase):
    def test_mark_survives_the_design_attack_on_three_image_kinds(self):
        for kind in ("smooth", "photo", "gradient"):
            with self.subTest(kind=kind):
                src = synthetic(seed=7, kind=kind)
                marked, report = prov.mark_and_verify(src, 987654)
                self.assertTrue(report["ok"], report)
                self.assertGreaterEqual(report["psnr_db"], 42.0, report)
                self.assertEqual(report["clean"]["job_id"], 987654)
                self.assertEqual(report["after_crop_resize_jpeg"]["job_id"], 987654)

    def test_common_square_render_sizes_publish_and_read_back(self):
        """Row 316: 768 and 1024 square renders were refused by the publish gate.

        The payload map used to be (i % 32)*32 + (j % 32) mod 48. 32*32 = 1024 is not a
        multiple of 48, so crossing a tile boundary shifted the bit index by 16 and an
        image wider than one 32-block tile carried two different rotations at once —
        undecodable at 768 and 1024, while at 512 the decoded area was under one tile
        and it worked. The map is now linear ((16*i + 3*j) mod 48), so a block-lattice
        shift is an exact rotation at every size.
        """
        for size in (512, 768, 1024):
            with self.subTest(size=size):
                src = synthetic(seed=7, size=size)
                marked, report = prov.mark_and_verify(src, 987654)
                self.assertTrue(report["ok"], report)
                self.assertEqual(report["clean"]["job_id"], 987654)
                self.assertEqual(report["after_crop_resize_jpeg"]["job_id"], 987654)
                self.assertGreaterEqual(report["psnr_db"], 42.0, report)

    def test_a_plain_backdrop_render_publishes_at_every_size(self):
        """Row 317: a near-black backdrop made the 512 px publish gate refuse.

        Measured 2026-11-28 on brand/x-idle-gpu-square.png: 512 x 512 was refused
        (best_margin 0.43) while 768 and 1024 published. The votes were an unweighted
        majority, so the *textured* blocks — the ones resampling and JPEG rebuild
        worst — outvoted the smooth backdrop blocks that carried the bit cleanly.
        The vote is now weighted by quantisation confidence and attenuated by AC
        energy; this asserts the whole 512/768/1024 range on a flat backdrop, and
        that an unmarked flat image still decodes nothing.
        """
        for size in (512, 768, 1024):
            with self.subTest(size=size):
                src = flat_backdrop_asset(size=size)
                marked, report = prov.mark_and_verify(src, 6612)
                self.assertTrue(report["ok"], report)
                self.assertEqual(report["after_crop_resize_jpeg"]["job_id"], 6612)
                self.assertGreaterEqual(report["psnr_db"], 42.0, report)
        for value in (0, 16, 128, 240):
            with self.subTest(unmarked_grey=value):
                plain = Image.new("RGB", (512, 512), (value, value, value))
                self.assertIsNone(prov.decode_image(plain)[0])

    def test_crop_to_70_then_resize_then_jpeg80_decodes_the_job_id(self):
        src = synthetic(seed=3)
        marked, report = prov.mark_and_verify(src, 123456789)
        self.assertTrue(report["ok"], report)
        self.assertEqual(
            report["after_crop_resize_jpeg"]["evidence"]["scale"] <= 1.0,
            True,
            report["after_crop_resize_jpeg"],
        )

    def test_a_different_image_does_not_decode(self):
        marked, _ = prov.mark_and_verify(synthetic(seed=11), 111)
        other, _ = prov.mark_and_verify(synthetic(seed=12), 222)
        unmarked = synthetic(seed=13)
        self.assertEqual(prov.decode_image(marked)[0], 111)
        self.assertEqual(prov.decode_image(other)[0], 222)
        self.assertIsNone(prov.decode_image(unmarked)[0])

    def test_an_unreadable_mark_is_refused_rather_than_published(self):
        src = synthetic(seed=5)
        # A step this small cannot survive a uint8 round trip: the guard must say so.
        old = prov.STEP
        try:
            prov.STEP = 2.0
            _, report = prov.mark_and_verify(src, 42)
        finally:
            prov.STEP = old
        self.assertFalse(report["ok"], report)
        self.assertIn("error", report)


class PublishGateTest(unittest.TestCase):
    """The diffusion path's publish gate: a file exists only when the mark reads back."""

    def test_publish_gate_writes_a_marked_artifact(self):
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "out.png"
            report = prov.publish_image(synthetic(seed=31), str(out), 9911)
            self.assertTrue(out.exists())
            self.assertTrue(report["ok"], report)
            self.assertEqual(prov.decode_image(Image.open(out))[0], 9911)

    def test_publish_gate_refuses_and_leaves_no_file(self):
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "out.png"
            src = synthetic(seed=32)
            src.save(out)  # the helper has already written the image at this point
            with self.assertRaises(RuntimeError):
                prov.publish_image(src, str(out), 9912, step=1.0)
            self.assertFalse(out.exists(), "an unverifiable artifact must not be left on disk")


class CliTest(unittest.TestCase):
    def test_cli_embed_then_verify(self):
        with tempfile.TemporaryDirectory() as td:
            src = Path(td) / "src.png"
            out = Path(td) / "marked.png"
            synthetic(seed=21).save(src)
            r = subprocess.run([sys.executable, str(MOD_PATH), "embed", str(src), "555",
                                "--out", str(out)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            self.assertTrue(out.exists())
            payload = json.loads(r.stdout)
            self.assertTrue(payload["ok"])
            self.assertGreaterEqual(payload["report"]["psnr_db"], 42.0)
            v = subprocess.run([sys.executable, str(MOD_PATH), "verify", str(out)],
                               capture_output=True, text=True)
            self.assertEqual(v.returncode, 0, v.stdout + v.stderr)
            got = json.loads(v.stdout)
            self.assertTrue(got["verified"])
            self.assertEqual(got["job_id"], 555)

    def test_cli_refuses_to_write_when_the_mark_cannot_be_read_back(self):
        with tempfile.TemporaryDirectory() as td:
            src = Path(td) / "src.png"
            out = Path(td) / "marked.png"
            synthetic(seed=22).save(src)
            # Force the reject path by shrinking the step below the noise floor.
            r = subprocess.run(
                [sys.executable, "-c",
                 "import sys; sys.path.insert(0, %r); import gpn_provenance as p; "
                 "p.STEP = 1.0; sys.exit(p.main(['x','embed',%r,'7','--out',%r]))"
                 % (str(MOD_PATH.parent), str(src), str(out))],
                capture_output=True, text=True)
            self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
            self.assertFalse(out.exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
