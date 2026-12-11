"""The shop from inventory.meta, and the adapter that lets meta-lang drive it.

    python3 inventory.py   reads one meta-machine/v1 trace on stdin

meta-lang tests a multi-step action in its sequential view: each `checkout`
runs all its steps before the next call. Set INVENTORY_BUG=1 to sell even
when the shelf is empty.
"""

import json
import os
import sys


class Rejected(Exception):
    pass


class Shop:
    def __init__(self):
        self.stock, self.held, self.sold = 1, 0, 0

    def checkout(self):
        if self.stock <= 0 and not os.environ.get("INVENTORY_BUG"):
            raise Rejected("out of stock")
        self.stock -= 1
        self.held += 1  # reserve
        self.charge()
        self.held -= 1  # commit
        self.sold += 1

    def charge(self):
        pass  # the payment provider

    def expire(self):
        # Only crashed checkouts leave units held; a sequential shop has none.
        if self.held <= 0:
            raise Rejected("nothing to expire")
        self.held -= 1
        self.stock += 1

    def snapshot(self):
        return {"stock": self.stock, "held": self.held, "sold": self.sold}


def run(request):
    shop, results = Shop(), []
    for step in request["steps"]:
        try:
            getattr(shop, step["action"])(**step["args"])
            results.append({"ok": True, "state": shop.snapshot()})
        except Rejected as e:
            results.append({"ok": False, "error": str(e), "state": shop.snapshot()})
    return {"init": Shop().snapshot(), "steps": results}


if __name__ == "__main__":
    print(json.dumps(run(json.load(sys.stdin))))
