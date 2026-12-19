#!/usr/bin/env python3
"""Run an SMT-LIB export through z3 and hold every answer to the coverage list.

    python3 scripts/smt-check.py target/release/meta z3 examples/escrow/escrow.meta

The export and its `--coverage-out` list are produced together. The check
fails when z3 exits non-zero or reports an error, when the number of answers
differs from the number of emitted obligations (an empty output included),
or when any answer is not `unsat`. Skipped conditions are printed, and with
`--require-complete` they fail the check too.
"""
import json
import os
import subprocess
import sys
import tempfile


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    strict = "--require-complete" in sys.argv
    if len(args) != 3:
        sys.exit(__doc__)
    meta, z3, spec = args
    work = tempfile.mkdtemp()
    smt = os.path.join(work, "out.smt2")
    cov_path = os.path.join(work, "coverage.json")
    cmd = [meta, "compile", spec, "--emit", "smt2", "-o", smt, "--coverage-out", cov_path]
    if strict:
        cmd.append("--require-complete")
    exported = subprocess.run(cmd, capture_output=True, text=True)
    if exported.returncode != 0:
        sys.exit(f"export failed ({exported.returncode}):\n{exported.stderr}")
    cov = json.load(open(cov_path))
    expected = [i for i in cov["items"] if i.get("artifact") == "obligation"]
    for item in cov["items"]:
        if item["status"] == "skipped":
            owner = f"{item['machine']}." if item.get("machine") else ""
            print(f"skipped {item['kind']} {owner}{item['name']}: {item.get('reason')}")

    run = subprocess.run([z3, smt], capture_output=True, text=True)
    answers = [l.strip() for l in run.stdout.splitlines() if l.strip()]
    problems = []
    if run.returncode != 0:
        problems.append(f"z3 exited with {run.returncode}: {run.stderr.strip()}")
    errors = [a for a in answers if a.startswith("(error")]
    problems += [f"z3 reported {e}" for e in errors]
    verdicts = [a for a in answers if a in ("sat", "unsat", "unknown")]
    if len(verdicts) != len(expected):
        problems.append(f"{len(verdicts)} answers for {len(expected)} obligations")
    for item, verdict in zip(expected, verdicts):
        owner = f"{item['machine']}." if item.get("machine") else ""
        if verdict != "unsat":
            problems.append(f"{item['kind']} {owner}{item['name']}: {verdict} (expected unsat)")
    if not expected:
        problems.append("no obligations to check")
    for p in problems:
        print(f"FAIL {p}")
    print(f"{len(expected)} obligations, {len(problems)} problems")
    sys.exit(1 if problems else 0)


if __name__ == "__main__":
    main()
