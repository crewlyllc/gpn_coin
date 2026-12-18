#!/usr/bin/env python3
"""Generate a release checklist from GPN-LIST.md + the generic checklist.

Usage:  make-release-checklist.py 0.3.58

Reads every IN-PROGRESS item from GPN-LIST.md, copies docs/UPDATE-CHECKLIST.md,
inserts one tick-box line per item into a new "Items in this release" section
placed just before the push step, and writes docs/releases/<version>.md.

Idempotent: re-running for the same version preserves any boxes already ticked.
"""
import os, re, subprocess, sys

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LIST = os.path.join(REPO, "GPN-LIST.md")
TEMPLATE = os.path.join(REPO, "docs", "UPDATE-CHECKLIST.md")
OUTDIR = os.path.join(REPO, "docs", "releases")


# A row is `| id | status | text |` and MAY carry extra `|` columns/notes. The old
# regex demanded a fifth pipe, so a row whose text contains no pipe at all was
# silently dropped from the release checklist -- the item then never appeared as
# a box and could not be worked (row 237, 2026-11-22). Split on the first two
# pipes only and keep the rest of the row as the description.
#
# The status cell is read as its LEADING TOKEN, so an annotated status such as
# `IN-PROGRESS (0.3.86 batch)` still counts as IN-PROGRESS. The previous exact
# `[A-Z-]+` match silently dropped rows 307 and 308 from the 0.3.86 checklist
# while they were bundled -- the same failure mode as row 237, one layer up.
ROW_RE = re.compile(r"^\|\s*(\d+)\s*\|\s*([A-Za-z][A-Za-z-]*)\b[^|]*\|\s*(.*?)\s*\|?\s*$")
# A line that claims to be a list row. Used to prove every one of them parsed: a row the
# regexp cannot read is an item that silently vanishes from the checklist, which is exactly
# how row 326 was left out of the 0.3.89 bundle (2026-12-01) — it was IN-PROGRESS, its line
# simply had no trailing `|`. Silence is not a pass, so an unread row is now an ERROR.
ROWISH_RE = re.compile(r"^\|\s*\d+\s*\|")

KNOWN = {"COMPLETE", "NEW", "IN-PROGRESS", "BLOCKED", "AWAITING-OWNER", "TODO", "MOVED"}


def _all_statuses():
    """Every distinct status token in the list, so an unrecognised one is visible."""
    seen = []
    for line in open(LIST):
        m = ROW_RE.match(line.rstrip("\n"))
        if m and m.group(2).upper() not in seen:
            seen.append(m.group(2).upper())
    return seen


def _rows(status):
    out = []
    for line in open(LIST):
        m = ROW_RE.match(line.rstrip("\n"))
        if not m or m.group(2).upper() != status:
            continue
        text = m.group(3).replace("`|`", "|")
        out.append((m.group(1), text, ""))
    return out


def unreadable_rows():
    """Rows that look like list entries but that ROW_RE cannot read: (lineno, line)."""
    bad = []
    for n, line in enumerate(open(LIST), 1):
        stripped = line.rstrip("\n")
        if ROWISH_RE.match(stripped) and not ROW_RE.match(stripped):
            bad.append((n, stripped[:120]))
    return bad


def items():
    """Return [(id, title, acceptance)] for every IN-PROGRESS row."""
    return _rows("IN-PROGRESS")


def blocked():
    return _rows("BLOCKED")


def main():
    if len(sys.argv) < 2:
        print("usage: make-release-checklist.py <version>"); return 1
    version = sys.argv[1]
    os.makedirs(OUTDIR, exist_ok=True)
    out_path = os.path.join(OUTDIR, version + ".md")

    bad = unreadable_rows()
    if bad:
        print("ERROR: GPN-LIST.md carries row(s) this script cannot read, so they would be "
              "missing from the checklist:", file=sys.stderr)
        for n, text in bad:
            print(f"  line {n}: {text}", file=sys.stderr)
        print("Fix the row (a missing trailing `|` is the usual cause) and re-run.", file=sys.stderr)
        return 2

    body = open(TEMPLATE).read()

    section = []
    for iid, title, accept in items():
        # keep the box one readable line: the title up to the acceptance clause,
        # the acceptance indented beneath it, evidence appended under that.
        short = title.split(" — done when")[0].split(".**")[0]
        short = short.replace("**", "").strip()
        short = (short[:110] + "…") if len(short) > 110 else short
        section.append(f"- [ ] **{iid} — {short}**")
        # the acceptance clause normally lives at the end of the description
        # column ("… — done when: …"); the fourth column is the discovery note.
        low = title.lower()
        if "done when:" in low:
            accept = title[low.index("done when:") + len("done when:"):]
        accept = re.sub(r"^done when:\s*", "", accept.strip())
        section.append(f"      - done when: {accept[:200]}")
        section.append("      - notes:")
    # BLOCKED rows are deliberately NOT added (owner decision 2026-11-18): a release
    # checklist contains only what must be done to ship this bundle. Blocked work lives on
    # GPN-LIST.md with its reason; including it here inflated the tick count with lines
    # that had nothing to do with the release.
    if not items():
        section.append("- (no IN-PROGRESS items — nothing bundled)")

    # Insert where the template says to: replace the marker comment under
    # "## 3b. Items in this release". Fall back to the old anchor, then the end.
    marker_re = re.compile(
        r"<!-- make-release-checklist\.py replaces this comment.*?-->", re.S)
    block = "\n".join(section).strip("\n")
    if marker_re.search(body):
        # A lambda, not the raw string: item titles contain backslashes and
        # backslash-sequences (`C:\gpn`, `\d`), which re.sub would interpret as
        # group references in the replacement and abort with
        # "missing < at position …". (Broke the 0.3.62 generation, 2026-11-19.)
        body = marker_re.sub(lambda _m: block, body, count=1)
    elif "## 3b. Items in this release" in body:
        body = body.replace("## 3b. Items in this release", "## 3b. Items in this release\n\n" + block, 1)
    elif "## 4. Push (once)" in body:
        body = body.replace("## 4. Push (once)", block + "\n\n## 4. Push (once)", 1)
    else:
        body += "\n" + block

    header = f"# Release {version} — checklist\n\nGenerated from GPN-LIST.md by make-release-checklist.py.\n"
    new = header + body

    # Preserve ticks from a previous generation of the same file.
    # Match on a PREFIX, not the whole line: a ticked box usually has evidence
    # appended, so an exact-match compare loses every tick on regeneration.
    # (That bug wiped 0.3.60's progress on 2026-11-18.)
    # Never regenerate a version that is already FILED (owner rule 2026-11-22, §0d of
    # every checklist). Added 2026-12-08 after 0.3.101 was archived while row 389 was
    # still IN-PROGRESS: the loop's step A2 looks for `docs/releases/<version>.md` and
    # would have regenerated a fresh, all-unticked checklist for a published release —
    # re-doing a whole release that already shipped. An archived checklist is the
    # authority; a NEW batch means a NEW version.
    archived = os.path.join(os.path.dirname(out_path), "archive", f"{version}.md")
    if os.path.exists(archived) and not os.path.exists(out_path):
        sys.exit(
            f"make-release-checklist: {version} is already FILED at {archived} "
            f"— refusing to regenerate a live checklist for a published release. "
            f"Bump the version for a new batch (scripts/bump-version.py patch)."
        )

    if os.path.exists(out_path):
        old = open(out_path).read()
        ticked = {}
        for line in old.splitlines():
            if line.startswith("- [x] "):
                body = line[6:]
                ticked[body[:70]] = line
        if ticked:
            out_lines = []
            for line in new.splitlines():
                if line.startswith("- [ ] "):
                    body = line[6:]
                    key = body[:70]
                    if key in ticked:
                        out_lines.append(ticked[key])
                        continue
                out_lines.append(line)
            new = "\n".join(out_lines) + "\n"

    open(out_path, "w").write(new)
    print(f"wrote {out_path}  ({len(items())} in-progress, {len(blocked())} blocked)")
    # Row 424: an open checklist IS a release in flight — lock the repo now, not
    # only at release-cut. Derive the repo from OUTDIR (docs/releases -> repo) so
    # the generator's unit tests, which point OUTDIR at a tmp dir with no
    # scripts/release-lock.sh, stay hermetic and never touch a real lock.
    repo_root = os.path.dirname(os.path.dirname(os.path.abspath(OUTDIR)))
    tool = os.path.join(repo_root, "scripts", "release-lock.sh")
    if os.path.isfile(tool):
        proc = subprocess.run(["bash", tool, "take", version], cwd=repo_root,
                              capture_output=True, text=True)
        out = (proc.stdout or "") + (proc.stderr or "")
        if proc.returncode != 0:
            print(out.rstrip(), file=sys.stderr)
            print(f"release-lock: could not lock the repo for {version} "
                  f"(exit {proc.returncode}) — the checklist is open but the repo is NOT locked",
                  file=sys.stderr)
            return proc.returncode
        print(out.strip() or f"release-lock: {version} taken")
    unknown = [s for s in _all_statuses() if s not in KNOWN]
    if unknown:
        print(f"WARNING: unrecognised status tokens (not bundled, not blocked): {unknown}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
