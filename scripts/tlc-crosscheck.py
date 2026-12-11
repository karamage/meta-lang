#!/usr/bin/env python3
"""Cross-check `meta verify`'s liveness verdicts against TLC.

Every combination of fairness (none, `fair`, `strong fair`) on three actions,
with and without a `fault` action, is checked against four temporal
properties, once by `meta verify` and once by TLC on the `--emit tla` export.
The two must agree on every case.

    python3 scripts/tlc-crosscheck.py target/release/meta tla2tools.jar
"""
import itertools
import os
import re
import subprocess
import sys
import tempfile

BASE = """type Phase = Idle | Busy | Done

spec x {
  machine W {
    state {
      phase: Phase,
      tries: Int where self in 0..=2,
    }

    init {
      phase: Idle,
      tries: 0,
    }

    property Finishes {
      eventually always phase == Done
    }

    property KeepsTrying {
      always eventually phase != Busy
    }

    FAIRSTART action start() {
      require phase == Idle and tries < 2
      step {
        phase = Busy
        tries = tries + 1
      }
    }

    FAULTKIND action crash() {
      require phase == Busy
      step {
        phase = Idle
      }
    }

    FAIRFIN action finish() {
      require phase == Busy
      step {
        phase = Done
      }
    }

    action reset() {
      require phase == Done and tries < 2
      step {
        phase = Idle
      }
    }
  }
}
"""

PROPS = {
    "Finishes": ("eventually always phase == Done", '<>[](phase = "Done")'),
    "KeepsTrying": ("always eventually phase != Busy", '[]<>(phase # "Busy")'),
    "Leads": (
        "phase == Busy leads_to phase in [Idle, Done]",
        '(phase = "Busy") ~> (phase \\in {"Idle", "Done"})',
    ),
    "Ev": ("eventually phase == Done", '<>(phase = "Done")'),
}
FAIR = ["", "fair ", "strong fair "]


def main():
    meta, jar = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
    work = tempfile.mkdtemp()
    base = re.sub(r"    property \w+ \{\n.*?\n    \}\n\n", "", BASE, flags=re.S)
    cases = mismatches = 0
    tally = {"ok": 0, "FAIL": 0}
    for start, crash, finish, reset in itertools.product(FAIR, ["", "fault "], FAIR, ["", "fair "]):
        spec = (
            base.replace("FAIRSTART ", start)
            .replace("FAULTKIND ", crash)
            .replace("FAIRFIN ", finish)
            .replace("    action reset", "    " + reset + "action reset")
        )
        path = os.path.join(work, "w.meta")
        open(path, "w").write(spec)
        tla = subprocess.run([meta, "compile", path, "--emit", "tla"], capture_output=True, text=True, check=True).stdout
        module = re.search(r"MODULE (\w+)", tla).group(1)
        for name, (meta_formula, tla_formula) in PROPS.items():
            cases += 1
            with_prop = spec.replace("    init {", f"    property {name} {{\n      {meta_formula}\n    }}\n\n    init {{", 1)
            open(path, "w").write(with_prop)
            run = subprocess.run([meta, "verify", path], capture_output=True, text=True)
            ours = "ok" if run.returncode == 0 else "FAIL" if "E0540" in run.stdout + run.stderr else "error"
            guard = "FaultsStop => " if "FaultsStop" in tla else ""
            cut = tla.rindex("====")
            open(os.path.join(work, module + ".tla"), "w").write(tla[:cut] + f"Prop == {guard}({tla_formula})\n" + tla[cut:])
            open(os.path.join(work, module + ".cfg"), "w").write("SPECIFICATION Spec\nPROPERTIES Prop\n")
            out = subprocess.run(
                ["java", "-cp", jar, "tlc2.TLC", "-deadlock", "-config", module + ".cfg", module + ".tla"],
                cwd=work, capture_output=True, text=True,
            ).stdout
            theirs = "FAIL" if "violated" in out else "ok" if "No error" in out else "error"
            tally[ours] = tally.get(ours, 0) + 1
            if ours != theirs:
                mismatches += 1
                print(f"MISMATCH {name} start={start!r} crash={crash!r} finish={finish!r} reset={reset!r}: meta {ours}, TLC {theirs}")
    print(f"{cases} cases ({tally['ok']} hold, {tally['FAIL']} violated), {mismatches} mismatches")
    sys.exit(1 if mismatches else 0)


if __name__ == "__main__":
    main()
