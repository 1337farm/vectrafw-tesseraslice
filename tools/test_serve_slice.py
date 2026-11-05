#!/usr/bin/env python3
"""Test tools/serve.py slice API end-to-end (spawns a real server on an ephemeral
port, slices the calibration cube with the release vectra-cli, checks the .vir
magic, and exercises the error paths). Exits 0 on pass.

Run: python3 tools/test_serve_slice.py
Requires: target/release/vectra-cli built (cargo build --release -p vectra-cli).
"""
import http.client
import json
import os
import socket
import subprocess
import sys
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CLI = os.path.join(REPO, "target/release/vectra-cli")
CUBE = os.path.join(REPO, "tests/fixtures/calibration_cube.stl")
VIR_MAGIC = b"VIRC"


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def main():
    if not os.path.isfile(CLI):
        print("SKIP: %s missing (build with cargo build --release -p vectra-cli)" % CLI)
        return 0
    port = free_port()
    proc = subprocess.Popen([sys.executable, os.path.join(REPO, "tools/serve.py"),
                             "--port", str(port), "--host", "127.0.0.1"],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    fails = []
    try:
        # wait for server
        for _ in range(50):
            try:
                c = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
                c.request("GET", "/api/slice/status")
                r = c.getresponse()
                if r.status == 200:
                    break
            except OSError:
                time.sleep(0.2)
        else:
            print("FAIL: server did not start")
            return 1

        def check(name, cond):
            print(("ok   - " if cond else "FAIL - ") + name)
            if not cond:
                fails.append(name)

        st = json.loads(r.read())
        check("status ok=true, cli exists, default stl = benchy", st.get("ok") and "benchy" in st.get("default_stl", ""))

        # static serving still works (viewer page)
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
        c.request("GET", "/viewer/index.html")
        r = c.getresponse()
        check("GET /viewer/index.html -> 200", r.status == 200)
        r.read()

        # slice uploaded cube STL
        body = open(CUBE, "rb").read()
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=300)
        c.request("POST", "/api/slice?name=calibration_cube.stl", body=body,
                  headers={"Content-Type": "application/octet-stream", "Content-Length": str(len(body))})
        r = c.getresponse()
        data = r.read()
        check("POST /api/slice?name=cube.stl -> 200", r.status == 200)
        check("response is a .vir (VIRC magic, non-trivial size)", data[:4] == VIR_MAGIC and len(data) > 1000)
        check("X-Slice-Name header = calibration_cube.vir", r.getheader("X-Slice-Name") == "calibration_cube.vir")

        # server-default benchy slice
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=600)
        c.request("POST", "/api/slice?default=benchy")
        r = c.getresponse()
        data = r.read()
        check("POST /api/slice?default=benchy -> 200 VIRC", r.status == 200 and data[:4] == VIR_MAGIC)

        # error paths
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
        c.request("POST", "/api/slice?name=../evil.stl", body=b"x")
        r = c.getresponse(); r.read()
        check("path-traversal name rejected (400)", r.status == 400)
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
        c.request("POST", "/api/slice?name=x.stl", body=b"")
        r = c.getresponse(); r.read()
        check("empty body rejected (400)", r.status == 400)
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=120)
        c.request("POST", "/api/slice?name=garbage.stl", body=b"not an stl at all" * 100,
                  headers={"Content-Length": str(len(b"not an stl at all" * 100))})
        r = c.getresponse()
        j = json.loads(r.read())
        check("garbage STL -> 500 with JSON error", r.status == 500 and "error" in j)
    finally:
        proc.terminate()
        proc.wait(timeout=10)

    if fails:
        print("%d check(s) failed" % len(fails))
        return 1
    print("PASS: serve.py slice API")
    return 0


if __name__ == "__main__":
    sys.exit(main())
