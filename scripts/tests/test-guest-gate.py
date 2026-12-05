#!/usr/bin/env python3
"""scripts/guest-gate.ps1 must be usable as a venue and safe as a reset.

Row 370: the stranger lifecycle had no clean-guest venue, so every release's
section 0e gate was ticked "n/a". The venue is this wrapper, and a venue that
silently fails to reset is worse than no venue: the next run's "PASS" would be
a pass on a dirty machine.

Static + dry-run checks, no Hyper-V needed:
  1. ASCII only (Windows PowerShell 5.1 decodes with the ANSI codepage).
  2. parses under pwsh 7 ([Parser]::ParseFile).
  3. -DryRun exits 0 and prints the reset block (inspection without a VM).
  4. the reset block removes processes, GPN-* tasks and the install dir, and
     reports what it removed (a reset with no output cannot be trusted).
  5. the lifecycle script is fetched by the GUEST from the public mirror and
     verified against a sha256, and a mismatch is a hard failure (91).
  6. -Dispatch exists and returns without waiting (the release loop must never
     wait inside a run).
  7. the reset never deletes outside the install dir / .gpn / C:\\gpn-test
     (no Remove-Item on a root or a user profile directory).

Run: python3 scripts/tests/test-guest-gate.py
"""
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "guest-gate.ps1"

PWSH_CANDIDATES = [
    Path.home() / ".local/share/pwsh-7.4.6/pwsh",
    Path("/usr/bin/pwsh"),
    Path("/usr/local/bin/pwsh"),
]

failures = []


def check(name, ok, detail=""):
    print(f"{'PASS' if ok else 'FAIL'} {name}" + (f" -- {detail}" if detail else ""))
    if not ok:
        failures.append(name)


def main():
    text = SCRIPT.read_text(encoding="utf-8")

    # 1. ASCII only
    bad = [(i, c) for i, c in enumerate(text) if ord(c) > 0x7F]
    check("ascii-only", not bad, f"{len(bad)} non-ascii chars" if bad else "")

    # 4/7. reset content + destructive-scope discipline
    check("reset-stops-processes", "Stop-Process" in text)
    check("reset-unregisters-tasks", "Unregister-ScheduledTask" in text and "'GPN-*'" in text)
    check("reset-removes-install-dir", "$env:InstallDir" in text and "$env:InstallDir, 'C:\\gpn-test'" in text)
    check("reset-reports-what-it-removed", "RESET removed:" in text)
    check("reset-reports-clean-check", "RESET check: install-dir-exists=" in text)
    # Removing is not the same as removed: a silent Remove-Item failure left
    # C:\gpn behind while the log said 'dir:C:\gpn' (measured 2026-12-05 twice).
    # The reset must verify, retry, and FAIL rather than run a gate on a dirty guest.
    check("reset-verifies-removal", "RESET RESULT=FAIL" in text and "rd /s /q" in text)
    check("reset-fails-when-dirty", re.search(r"RESET RESULT=FAIL.*\n", text) is not None
          and "still not clean after the reset" in text)
    risky = re.findall(r"Remove-Item[^\n]*", text)
    check("no-root-deletes", not any(
        re.search(r"Remove-Item[^\n]*\$env:(SystemRoot|windir|ProgramFiles)\b", r) or
        re.search(r"Remove-Item[^\n]*-LiteralPath 'C:\\\\?'\s", r)
        for r in risky), f"{len(risky)} Remove-Item sites inspected")

    # 5. fetch + verify
    check("guest-fetches-lifecycle", "curl.exe -fsSL" in text)
    check("sha256-enforced", "Get-FileHash" in text and "!= expected" in text.replace("! = expected", "!= expected"))
    check("mismatch-exits-91", re.search(r"exit 91", text) is not None)

    # 6. dispatch
    check("dispatch-switch", "[switch] $Dispatch" in text and "not waiting (-Dispatch)" in text)

    pwsh = next((p for p in PWSH_CANDIDATES if p.exists()), None)
    if not pwsh:
        print("SKIP parse/dry-run checks -- no pwsh on this host")
        return finish()

    # 2. parse
    parse = (
        "$t=$null;$e=$null;"
        f"[void][System.Management.Automation.Language.Parser]::ParseFile('{SCRIPT}',[ref]$t,[ref]$e);"
        "if($e.Count){$e|%{$_.Message};exit 1}else{'parse-ok'}"
    )
    r = subprocess.run([str(pwsh), "-NoProfile", "-Command", parse], capture_output=True, text=True)
    check("parses-under-pwsh", r.returncode == 0 and "parse-ok" in r.stdout, r.stdout.strip()[:200])

    # 3. dry run (no VM touched)
    r = subprocess.run(
        [str(pwsh), "-NoProfile", "-File", str(SCRIPT),
         "-VMName", "GPN-NOTAREALVM", "-GuestUser", "Administrator",
         "-GuestPassword", "x", "-DryRun"],
        capture_output=True, text=True,
    )
    out = r.stdout + r.stderr
    check("dry-run-exits-0", r.returncode == 0, f"rc={r.returncode} {out.strip()[:200]}")
    check("dry-run-prints-reset", "Stop-Process" in out and "Unregister-ScheduledTask" in out)
    check("dry-run-prints-task-line", "powershell -File C:\\stranger-lifecycle.ps1" in out)

    # 3a2. the guest task runs through cmd.exe, so its redirection must be CMD
    # syntax. PowerShell's '*>' silently turned into "run *" and the lifecycle
    # never started (2026-12-04 18:34, GPN-209).
    src = SCRIPT.read_text(encoding="utf-8")
    check("task-redirect-is-cmd-syntax", "*>' + $Log" not in src and "' > ' + $Log + ' 2>&1'" in src)
    check("task-start-is-verified", "-lt 12" in src and "wrote no log" in src)
    # 3a3. the run block must not name its argument parameter $Args: PowerShell's
    # automatic unbound-argument variable overwrites it with @(), which dropped
    # the entire -File argument list and left an interactive powershell sitting
    # Running with only its banner in the log (2026-12-04 18:35, GPN-209).
    check("task-args-are-not-the-automatic-variable",
          "param($Task, $Args, $Log)" not in src and "'powershell.exe ' + $ArgLine" in src)
    check("task-start-proves-the-script-ran",
          "notmatch 'stranger lifecycle'" in src)
    # 3a4. the lifecycle must run as the real guest USER, not SYSTEM: install.ps1
    # registers autostart for the current identity, and under SYSTEM schtasks
    # answered 'No mapping between account names and security IDs was done'
    # (2026-12-04 19:00, GPN-209), aborting the install at step 1b.
    check("task-runs-as-the-guest-user",
          "-UserId $RunUser -LogonType S4U" in src and "UserId 'SYSTEM'" not in src)
    # 3a5. reset must also wipe the real user's .gpn + Startup shortcut, which a
    # SYSTEM task cannot see through $env:USERPROFILE.
    check("reset-covers-the-user-profile",
          "CurrentVersion\\ProfileList" in src and "GPN Node.lnk" in src)
    # 3a6. the report must be per-run: two dispatches 74 s apart both appended to
    # C:\lifecycle-report.txt and the file carried two step-3 verdicts
    # (2026-12-04 19:20/19:21, GPN-209).
    check("report-path-is-per-run",
          "C:\\lifecycle-report.txt'" not in src and
          "'C:\\lifecycle-report-{0}.txt'" in src)
    # 3a7. a second dispatch while the guest task is Running must be refused
    # (wrapper 94), not raced: the live instance keeps appending its own verdict.
    check("refuses-a-second-live-run",
          "Die 94" in src and "schtasks /query /tn" in src and "Running" in src)

    # 3b. a missing VM must be a named wrapper failure, not a stack trace
    r = subprocess.run(
        [str(pwsh), "-NoProfile", "-File", str(SCRIPT),
         "-VMName", "GPN-NOTAREALVM", "-GuestUser", "Administrator",
         "-GuestPassword", "x", "-HostLogDir", "/tmp/guest-gate-test"],
        capture_output=True, text=True,
    )
    check("missing-vm-exits-90", r.returncode == 90, f"rc={r.returncode}")
    check("missing-vm-names-the-cause", re.search(r"no such VM|no Hyper-V cmdlets", r.stdout + r.stderr) is not None)
    shutil.rmtree("/tmp/guest-gate-test", ignore_errors=True)
    return finish()


def finish():
    if failures:
        print(f"\n{len(failures)} check(s) failed: {', '.join(failures)}")
        return 1
    print("\nall checks passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
