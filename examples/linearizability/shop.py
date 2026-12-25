"""A tiny shop hammered by real threads. Prints the history the clients saw.

    python3 shop.py            > history.jsonl   # correct: one lock per call
    python3 shop.py --broken   > history.jsonl   # check-then-act without the lock

Each line is one call: who made it, when it started and returned (nanoseconds
from one monotonic clock), and what the caller was told.
"""

import argparse
import contextlib
import json
import random
import threading
import time


class Shop:
    def __init__(self, broken):
        self.stock, self.sold = 3, 0
        self.lock = contextlib.nullcontext() if broken else threading.Lock()
        self.pause = 0.0005 if broken else 0

    def buy(self):
        with self.lock:
            if self.stock <= 0:
                return False, self.stock
            seen = self.stock
            time.sleep(self.pause)  # a database round trip would sit here
            self.stock = seen - 1
            self.sold += 1
            return True, self.stock

    def refund(self):
        with self.lock:
            if self.sold <= 0:
                return False, self.stock
            self.sold -= 1
            self.stock += 1
            return True, self.stock


def client(name, shop, rng, calls, history):
    for _ in range(calls):
        action = rng.choice(["buy", "buy", "refund"])
        start = time.monotonic_ns()
        ok, stock = getattr(shop, action)()
        end = time.monotonic_ns()
        # `list.append` is atomic in CPython, so the log needs no lock of its own.
        history.append(
            {"process": name, "action": action, "start": start, "end": end,
             "ok": ok, "state": {"stock": stock}}
        )
        time.sleep(rng.random() / 2000)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--broken", action="store_true")
    p.add_argument("--seed", type=int, default=0)
    p.add_argument("--clients", type=int, default=4)
    p.add_argument("--calls", type=int, default=50)
    a = p.parse_args()

    shop, history = Shop(a.broken), []
    threads = [
        threading.Thread(
            target=client,
            args=(f"c{i}", shop, random.Random(a.seed * 1000 + i), a.calls, history),
        )
        for i in range(a.clients)
    ]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    for call in sorted(history, key=lambda c: c["start"]):
        print(json.dumps(call))


if __name__ == "__main__":
    main()
