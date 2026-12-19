#!/usr/bin/env python3
"""Cross-check `meta verify`'s liveness verdicts against TLC.

Every combination of fairness (none, `fair`, `strong fair`) on three actions,
with and without a `fault` action, is checked against four temporal
properties, once by `meta verify` and once by TLC on the `--emit tla` export.
The two must agree on every case. Each property is checked by TLC as a formula
appended by this script. A property `meta verify` proves is checked again as
the export itself states it, with the `.cfg` built from the module's own `TLC:`
comment, so a property the export drops or mistranslates cannot pass
unnoticed; for a violated one, `meta compile` must refuse to export.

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


def cfg_from_comment(tla):
    """The `.cfg` the export asks for in its `\\* TLC:` comment."""
    line = next(l for l in tla.splitlines() if l.startswith("\\* TLC:"))
    words = line.split()[2:]
    cfg, key = {}, None
    for w in words:
        if w in ("SPECIFICATION", "INVARIANTS", "PROPERTIES"):
            key = w
            cfg[key] = []
        else:
            cfg[key].append(w)
    return "".join(f"{k} {' '.join(v)}\n" for k, v in cfg.items()), cfg.get("PROPERTIES", [])


def tlc(jar, work, module):
    run = subprocess.run(
        ["java", "-cp", jar, "tlc2.TLC", "-deadlock", "-config", module + ".cfg", module + ".tla"],
        cwd=work, capture_output=True, text=True,
    )
    out = run.stdout + run.stderr
    if "violated" in out:
        return "FAIL"
    # Success needs TLC's own words: an empty or truncated run is an error.
    if "No error has been found" in out and "states generated" in out:
        return "ok"
    return "error"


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
            theirs = tlc(jar, work, module)
            tally[ours] = tally.get(ours, 0) + 1
            if ours != theirs:
                mismatches += 1
                print(f"MISMATCH {name} start={start!r} crash={crash!r} finish={finish!r} reset={reset!r}: meta {ours}, TLC {theirs}")

            # The export's own statement of the property, configured by its
            # comment. `meta compile` exports only a model that verifies, so a
            # violated property must be refused rather than exported.
            export = subprocess.run([meta, "compile", path, "--emit", "tla"], capture_output=True, text=True)
            if ours != "ok":
                if export.returncode == 0:
                    mismatches += 1
                    print(f"EXPORTED {name} start={start!r} crash={crash!r} finish={finish!r} reset={reset!r}: meta {ours}, yet compile exported the model")
                continue
            if export.returncode != 0:
                mismatches += 1
                print(f"NOT EXPORTED {name}: compile failed on a model that verifies: {export.stderr.strip()[:200]}")
                continue
            own = export.stdout
            cfg, props = cfg_from_comment(own)
            if name not in props:
                mismatches += 1
                print(f"MISSING {name}: the export's TLC comment does not list it")
                continue
            open(os.path.join(work, module + ".tla"), "w").write(own)
            open(os.path.join(work, module + ".cfg"), "w").write(cfg)
            exported = tlc(jar, work, module)
            if ours != exported:
                mismatches += 1
                print(f"MISMATCH (exported) {name} start={start!r} crash={crash!r} finish={finish!r} reset={reset!r}: meta {ours}, TLC {exported}")
    print(f"{cases} cases ({tally['ok']} hold, {tally['FAIL']} violated, {tally.get('error', 0)} errors), {mismatches} mismatches")
    sys.exit(1 if mismatches or tally.get("error") else 0)


if __name__ == "__main__":
    main()
