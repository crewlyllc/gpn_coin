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


class PayloadTest(unittest.TestCase):
    def test_pack_unpack_round_trip(self):
        for job in (0, 1, 123456789, (1 << 28) - 1):
            self.assertEqual(prov.unpack(prov.pack(job)), (prov.VERSION, job))

    def test_out_of_range_job_is_refused(self):
        with self.assertRaises(ValueError):
            prov.pack(1 << 28)

    def test_crc_rejects_a_corrupt_payload(self):
        val = prov.pack(4242)
        self.assertIsNotNone(prov.unpack(val))
        self.assertIsNone(prov.unpack(val ^ 0x0000_0000_0001))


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
