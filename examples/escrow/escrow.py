"""A tiny escrow service and the adapter that lets meta-lang drive it.

    python3 escrow.py fee       reads one meta-decision/v1 request on stdin
    python3 escrow.py machine   reads one meta-machine/v1 trace on stdin

Set ESCROW_BUG=1 to plant the bug from the README: release() forgets that a
dispute freezes the funds.
"""

import json
import os
import sys


class Rejected(Exception):
    pass


class Escrow:
    def __init__(self):
        self.status = "Open"
        self.held = 0

    def deposit(self, amount):
        if self.status != "Open":
            raise Rejected("already funded")
        self.status, self.held = "Funded", amount

    def dispute(self):
        if self.status != "Funded":
            raise Rejected("nothing to dispute")
        self.status = "Disputed"

    def release(self):
        allowed = ("Funded", "Disputed") if os.environ.get("ESCROW_BUG") else ("Funded",)
        if self.status not in allowed:
            raise Rejected("funds are not releasable")
        self.status, self.held = "Released", 0

    def refund(self):
        if self.status not in ("Funded", "Disputed"):
            raise Rejected("nothing to refund")
        self.status, self.held = "Refunded", 0

    def snapshot(self):
        return {"status": self.status, "held": self.held}


def fee(plan, amount):
    if plan == "Pro":
        return 0
    return 0 if amount < 1_000 else 50


def run_machine(request):
    escrow, results = Escrow(), []
    for step in request["steps"]:
        try:
            getattr(escrow, step["action"])(**step["args"])
            results.append({"ok": True, "state": escrow.snapshot()})
        except Rejected as e:
            results.append({"ok": False, "error": str(e), "state": escrow.snapshot()})
    return {"init": Escrow().snapshot(), "steps": results}


if __name__ == "__main__":
    request = json.load(sys.stdin)
    if sys.argv[1] == "fee":
        print(json.dumps(fee(**request["args"])))
    else:
        print(json.dumps(run_machine(request)))
