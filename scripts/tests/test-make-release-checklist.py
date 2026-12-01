#!/usr/bin/env python3
"""Tests for make-release-checklist.py — the generator that turns GPN-LIST.md into a release
checklist.

Two failures are guarded here, both real:

  * row 237 (2026-11-22) — a row whose text carried no extra `|` was dropped from the
    checklist, so the item never appeared as a box and could never be worked.
  * row 326 (2026-12-01) — an IN-PROGRESS row whose line had no TRAILING `|` was dropped the
    same way while 0.3.89 was being bundled: five fixes went in, four boxes came out, and the
    generator printed `5 in-progress` without complaint. A row the script cannot read is now
    an error naming the line, not a silence.
"""
import importlib.util, io, os, shutil, sys, tempfile, contextlib

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
_spec = importlib.util.spec_from_file_location("mrc", os.path.join(REPO, "scripts", "make-release-checklist.py"))
mrc = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(mrc)

fails = []
checks = [0]


def eq(got, want, why):
    checks[0] += 1
    if got != want:
        fails.append(f"FAIL {why}: got {got!r}, want {want!r}")
        print(f"FAIL {why}: got {got!r}, want {want!r}")


TEMPLATE = """# Release <v> — checklist

## 3b. Items in this release  <!-- generator inserts them here, do NOT hand-edit -->

<!-- make-release-checklist.py replaces this comment with one box per IN-PROGRESS row from
     GPN-LIST.md. Nothing else goes in this section: no blocked rows, no notes, no samples. -->

## 4. Push (once)

- [ ] push
"""

GOOD = "| 901 | IN-PROGRESS | **well formed row** — done when: it parses | note |"
NO_TRAILING = "| 902 | IN-PROGRESS | **no trailing pipe** — done when: it still parses"
EXTRA_COLS = "| 903 | IN-PROGRESS | **many columns** — done when: it parses | a | b | c |"
PIPE_IN_TEXT = "| 904 | IN-PROGRESS | **a `|` in the text** — done when: it parses | n |"
NEW_ROW = "| 905 | NEW | **not bundled** — done when: later | n |"
BAD_ROW = "| 906 | 42 broken | x | n |"

tmp = tempfile.mkdtemp()
try:
    lst = os.path.join(tmp, "GPN-LIST.md")
    tpl = os.path.join(tmp, "UPDATE-CHECKLIST.md")
    out = os.path.join(tmp, "releases")
    open(tpl, "w").write(TEMPLATE)
    open(lst, "w").write("\n".join([
        "# GPN list", "",
        "| state | meaning |", "|---|---|", "| `NEW` | added |", "",
        GOOD, NO_TRAILING, EXTRA_COLS, PIPE_IN_TEXT, NEW_ROW, ""]) + "\n")

    real = (mrc.LIST, mrc.TEMPLATE, mrc.OUTDIR)
    mrc.LIST, mrc.TEMPLATE, mrc.OUTDIR = lst, tpl, out
    try:
        eq(mrc.unreadable_rows(), [], "a well-formed list has no unreadable rows")
    finally:
        mrc.LIST, mrc.TEMPLATE, mrc.OUTDIR = real

    # main() reads sys.argv; drive it that way so the real entry point is exercised.
    def run(version):
        mrc.LIST, mrc.TEMPLATE, mrc.OUTDIR = lst, tpl, out
        argv = sys.argv
        sys.argv = ["make-release-checklist.py", version]
        o, e = io.StringIO(), io.StringIO()
        try:
            with contextlib.redirect_stdout(o), contextlib.redirect_stderr(e):
                rc = mrc.main()
        finally:
            sys.argv = argv
        return rc, o.getvalue(), e.getvalue()

    rc, stdout, stderr = run("9.9.9")
    eq(rc, 0, "a readable list generates a checklist")
    body = open(os.path.join(out, "9.9.9.md")).read()
    for iid, why in [("901", "a well-formed row is bundled"),
                     ("902", "a row missing its trailing pipe is still bundled"),
                     ("903", "a row with extra columns is bundled"),
                     ("904", "a row carrying `|` in its text is bundled")]:
        eq(f"**{iid} —" in body, True, why)
    eq("**905 —" in body, False, "a NEW row is not bundled into a release")
    eq(stdout.count("in-progress"), 1, "the summary counts the bundle once")
    eq("4 in-progress" in stdout, True, "all four IN-PROGRESS rows are counted")

    # an unreadable row must stop the run and name the line, not vanish
    open(lst, "a").write(BAD_ROW + "\n")
    bad = mrc.unreadable_rows()
    eq(len(bad), 1, "one unreadable row is reported")
    eq(bad[0][0] > 0, True, "the report carries a line number")
    rc2, _, err2 = run("9.9.9")
    eq(rc2, 2, "an unreadable row refuses to generate a checklist")
    eq("cannot read" in err2, True, "the refusal says what is wrong")
    eq("line " in err2, True, "the refusal names the line")

    # a stale checklist keeps its ticks across a regeneration (0.3.60 regression)
    open(lst, "w").write(GOOD + "\n")
    rc3, _, _ = run("9.9.9")
    p = os.path.join(out, "9.9.9.md")
    text = open(p).read().replace("- [ ] **901 —", "- [x] **901 —")
    open(p, "w").write(text)
    rc4, _, _ = run("9.9.9")
    eq(rc4, 0, "regeneration succeeds")
    eq("- [x] **901 —" in open(p).read(), True, "a ticked box survives regeneration")
finally:
    shutil.rmtree(tmp, ignore_errors=True)

print(f"{checks[0]} checks passed, {len(fails)} failed" if not fails else "\n".join(fails))
sys.exit(1 if fails else 0)
