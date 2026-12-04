#!/usr/bin/env python3
"""test-pq-exposure-metric.py — row 360's tests, no node required.

What is asserted (each one is a way the metric could lie):
  · 99.91 % > 99.5 % while migration is incomplete  ⇒ the alarm fires;
  · 90 % while incomplete                            ⇒ quiet;
  · any figure once the migration marker is set      ⇒ quiet (disarmed);
  · a null share                                     ⇒ `unknown`, never `fired`
                                                        and never a clean bill;
  · a WINDOWED scan that saw no signer               ⇒ `unknown`, not "0.00 %"
    (measured 2026-12-03: last 60 blocks have no signed extrinsic, the whole chain
    is 99.91 % — reporting the window would have said the exposure was gone);
  · history is bounded and `latest` is the newest sample;
  · the alarm line the operator reads names the measurement and the row;
  · the shipped systemd units exist and run this script.

Run: scripts/tests/test-pq-exposure-metric.py
"""
import importlib.util
import json
import os
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, os.path.join(ROOT, "scripts"))

spec = importlib.util.spec_from_file_location(
    "pq_exposure_metric", os.path.join(ROOT, "scripts", "pq-exposure-metric.py"))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

NOW = 1764800000
FIG = {"head": 410068, "blocks_sampled": 410068, "distinct_signers": 25,
       "revealed_held": 18471018219954836238, "total_issuance": 18486749720079429055,
       "share_of_issuance": 0.9991490391570831}


class Threshold(unittest.TestCase):
    def test_above_bound_while_incomplete_fires(self):
        v = m.evaluate(FIG, NOW, 0.995, False)
        self.assertTrue(v["fired"])
        self.assertEqual(v["verdict"], "fired")

    def test_below_bound_while_incomplete_is_quiet(self):
        v = m.evaluate({**FIG, "share_of_issuance": 0.90}, NOW, 0.995, False)
        self.assertFalse(v["fired"])
        self.assertEqual(v["verdict"], "below-bound")

    def test_marker_disarms(self):
        v = m.evaluate(FIG, NOW, 0.995, True)
        self.assertFalse(v["fired"])
        self.assertEqual(v["verdict"], "migration-complete")

    def test_null_share_is_unknown_not_healthy(self):
        v = m.evaluate({**FIG, "share_of_issuance": None}, NOW, 0.995, False)
        self.assertFalse(v["fired"])
        self.assertEqual(v["verdict"], "unknown")

    def test_marker_file_disarms(self):
        with tempfile.TemporaryDirectory() as d:
            marker = os.path.join(d, "pq-migration-complete")
            self.assertFalse(m.migration_complete(marker))
            open(marker, "w").close()
            self.assertTrue(m.migration_complete(marker))


class Record(unittest.TestCase):
    def test_window_without_signers_is_unknown(self):
        # The guard the main() path applies: a flow window cannot clear a stock alarm.
        fig = {"head": 410068, "blocks_sampled": 60, "distinct_signers": 0,
               "revealed_held": 0, "total_issuance": 18538049719971271925,
               "share_of_issuance": 0.0}
        guarded = {**fig, "share_of_issuance": None} if not fig["distinct_signers"] else fig
        v = m.evaluate(guarded, NOW, 0.995, False)
        rec = m.build_record(guarded, v, "host", full_history=False)
        self.assertEqual(rec["verdict"], "unknown")
        self.assertIn("windowed scan", rec["unknown_reason"])

    def test_render_carries_the_number_and_state(self):
        v = m.evaluate(FIG, NOW, 0.995, False)
        txt = m.render(m.build_record(FIG, v, "host", True))
        self.assertIn("99.91 %", txt)
        self.assertIn("INCOMPLETE", txt)
        self.assertIn("FULL HISTORY", txt)
        self.assertIn("18,471,018.22", txt)  # planck rendered as tokens

    def test_alarm_text_names_measurement(self):
        v = m.evaluate(FIG, NOW, 0.995, False)
        a = m.alarm_record(m.build_record(FIG, v, "host", True))
        self.assertEqual(a["key"], "pq-exposure")
        self.assertIn("99.91 %", a["text"])
        self.assertEqual(a["measurement"]["distinct_signers"], 25)

    def test_history_is_bounded_and_latest_is_newest(self):
        v = m.evaluate(FIG, NOW, 0.995, False)
        rec = m.build_record(FIG, v, "host", True)
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "pq-exposure.json")
            for i in range(m.HISTORY_MAX + 7):
                m.update_history(p, {**rec, "at": NOW + i, "at_iso": f"t{i}"})
            doc = json.load(open(p))
        self.assertEqual(len(doc["history"]), m.HISTORY_MAX)
        self.assertEqual(doc["latest"]["at"], NOW + m.HISTORY_MAX + 6)
        self.assertEqual(doc["history"][0]["at"], NOW + 7)


class Triage(unittest.TestCase):
    def test_one_line_per_firing_with_its_own_attribution(self):
        v = m.evaluate(FIG, NOW, 0.995, False)
        a = m.alarm_record(m.build_record(FIG, v, "host", True))
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "NEEDS-TRIAGE.md")
            open(p, "w").write("# needs triage\n")
            self.assertTrue(m.append_triage(p, a))
            self.assertFalse(m.append_triage(p, a), "same firing must not be appended twice")
            text = open(p).read()
        self.assertEqual(text.count("ALARM-"), 1)
        self.assertIn("scripts/pq-exposure-metric.py", text)
        self.assertIn("row 360", text)
        # The row-276 writer's framing would be wrong provenance for this alarm.
        self.assertNotIn("incident-alarm.py", text)
        self.assertNotIn("row 276", text)

    def test_cooldown_reads_the_newest_alarm_ignoring_the_new_sample(self):
        v = m.evaluate(FIG, NOW, 0.995, False)
        rec = m.build_record(FIG, v, "host", True)
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "pq-exposure.json")
            m.update_history(p, {**rec, "at": NOW - 3600, "alarm": True})
            self.assertEqual(m.last_alarm_at(p), NOW - 3600)
            m.update_history(p, {**rec, "at": NOW, "alarm": True})
            self.assertEqual(m.last_alarm_at(p, exclude_at=NOW), NOW - 3600)
            empty = os.path.join(d, "none.json")
            self.assertIsNone(m.last_alarm_at(empty), "no file ⇒ no prior alarm")


class Shipped(unittest.TestCase):
    def test_units_run_this_script(self):
        svc = open(os.path.join(ROOT, "scripts/systemd/gpn-pq-exposure.service")).read()
        tmr = open(os.path.join(ROOT, "scripts/systemd/gpn-pq-exposure.timer")).read()
        self.assertIn("pq-exposure-metric.py", svc)
        self.assertIn("Type=oneshot", svc)
        self.assertIn("WantedBy=timers.target", tmr)
        self.assertIn("OnCalendar=", tmr)


if __name__ == "__main__":
    unittest.main(verbosity=2)
