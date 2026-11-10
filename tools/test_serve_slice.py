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

SLICE_TIMEOUT = 600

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
        check("status layer_height_mm = 0.228", st.get("layer_height_mm") == 0.228)
        dsi = st.get("default_stl_info") or {}
        check("status default benchy z 0..48 mm, est_layers = 211",
              dsi.get("z_min_mm") == 0.0 and dsi.get("z_max_mm") == 48.0 and dsi.get("est_layers") == 211)

        # streaming flow on the server-default benchy: start -> SSE progress -> result
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
        c.request("POST", "/api/slice/start?default=benchy")
        r = c.getresponse()
        job = json.loads(r.read()).get("job")
        check("POST /api/slice/start?default=benchy -> job id", bool(job))

        c = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
        c.request("GET", "/api/slice/result?job=" + job)
        r = c.getresponse(); r.read()
        check("result while running -> 409", r.status == 409)

        c = http.client.HTTPConnection("127.0.0.1", port, timeout=SLICE_TIMEOUT)
        c.request("GET", "/api/slice/progress?job=" + job)
        r = c.getresponse()
        check("progress -> 200 text/event-stream", r.status == 200 and "text/event-stream" in (r.getheader("Content-Type") or ""))
        events = []
        deadline = time.time() + 600
        while time.time() < deadline:
            line = r.readline()
            if not line:
                break
            line = line.strip()
            if line.startswith(b"data: "):
                events.append(json.loads(line[6:]))
                if events[-1].get("event") in ("complete", "error"):
                    break
        r.read()
        layer_evs = [e for e in events if e.get("event") == "layer"]
        check("progress streamed >= 200 layer events", len(layer_evs) >= 200)
        check("last layer event total_layers = 211", layer_evs and layer_evs[-1].get("total_layers") == 211)
        pkt_layers = [e for e in layer_evs if e.get("packets")]
        check("layer events carry production packets (hex 108B payloads), >= 200 non-empty layers",
              len(pkt_layers) >= 200 and all(len(p) == 216 and all(c in "0123456789abcdef" for c in p)
                                           for e in pkt_layers[:5] for p in e["packets"][:3]))
        check("terminal event = complete", events and events[-1].get("event") == "complete")

        c = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
        c.request("GET", "/api/slice/result?job=" + job)
        r = c.getresponse()
        data = r.read()
        check("result after complete -> 200 VIRC benchy.vir", r.status == 200 and data[:4] == VIR_MAGIC
              and r.getheader("X-Slice-Name") == "benchy.vir")
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
        c.request("GET", "/api/slice/result?job=" + job)
        r = c.getresponse(); r.read()
        check("result re-fetch (job consumed) -> 404", r.status == 404)
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
        c.request("GET", "/api/slice/progress?job=nosuchjob")
        r = c.getresponse(); r.read()
        check("progress unknown job -> 404", r.status == 404)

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

        # benchmark models list
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
        c.request("GET", "/api/slice/models")
        r = c.getresponse()
        m_json = json.loads(r.read())
        check("GET /api/slice/models -> 200", r.status == 200)
        check("models contains >= 10 standard benchmarks", len(m_json.get("models", [])) >= 10)
        check("models contains 3d_benchy and dragon", any(m["id"] == "3d_benchy" for m in m_json.get("models", [])) and any(m["id"] == "dragon" for m in m_json.get("models", [])))
        check("slicers contains tessera, prusa29, prusa30", len(m_json.get("slicers", [])) == 3)

        # slice benchmark model via start endpoint
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
        c.request("POST", "/api/slice/start?model=calibration_cube&slicer=tessera")
        r = c.getresponse()
        start_j = json.loads(r.read())
        check("POST /api/slice/start?model=calibration_cube -> 200 job", r.status == 200 and "job" in start_j)

        # multi-slicer benchmark endpoint test
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
        c.request("POST", "/api/slice/benchmark?model=calibration_cube")
        r = c.getresponse()
        bench_j = json.loads(r.read())
        check("POST /api/slice/benchmark?model=calibration_cube -> 200", r.status == 200)
        check("benchmark results has 3 slicer engines", len(bench_j.get("results", [])) == 3)
        check("benchmark results has tessera speedup", any(res["slicer"] == "tessera" and res["speedup"] is not None for res in bench_j.get("results", [])))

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
