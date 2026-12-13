#!/usr/bin/env python3
"""Test tools/serve.py slice API end-to-end on an ephemeral loopback port.
Release and debug CLI coverage pin VPB1-only storage and streaming; the debug
CLI avoids requiring a slow release rebuild for focused coverage. Exits 0 on pass.

Run: python3 tools/test_serve_slice.py
Requires target/release/vectra-cli and target/debug/vectra-cli.
"""
import base64
import binascii
import gzip
import http.client
import json
import os
import socket
import struct
import subprocess
import sys
import tempfile
import time

SLICE_TIMEOUT = 600

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RELEASE_CLI = os.path.join(REPO, "target/release/vectra-cli")
DEBUG_CLI = os.path.join(REPO, "target/debug/vectra-cli")
CUBE = os.path.join(REPO, "tests/fixtures/calibration_cube.stl")
VIR_MAGIC = b"VIRC"


def crc32c(data):
    """CRC-32C (Castagnoli), reflected polynomial, init/final XOR all ones."""
    if not hasattr(crc32c, "table"):
        table = []
        for n in range(256):
            value = n
            for _ in range(8):
                value = (value >> 1) ^ (0x82F63B78 if value & 1 else 0)
            table.append(value)
        crc32c.table = table
    crc = 0xFFFFFFFF
    for byte in data:
        crc = (crc >> 8) ^ crc32c.table[(crc ^ byte) & 0xFF]
    return crc ^ 0xFFFFFFFF


def decode_vpb1(block):
    """Strictly validate exactly one complete VPB1 block and reconstruct packets."""
    if len(block) < 16:
        raise ValueError("truncated VPB1 header")
    if block[:4] != b"VPB1":
        raise ValueError("bad VPB1 magic")
    count, encoded_len, expected_crc = struct.unpack_from("<III", block, 4)
    if count > 0xFFFFFFFF // 108:
        raise ValueError("VPB1 encoded length overflow")
    if encoded_len != count * 108:
        raise ValueError("VPB1 count/length mismatch")
    if len(block) < 16 + encoded_len:
        raise ValueError("truncated VPB1 byte-plane payload")
    if len(block) != 16 + encoded_len:
        raise ValueError("VPB1 trailing data")
    payload = block[16:]
    if crc32c(payload) != expected_crc:
        raise ValueError("VPB1 payload CRC32C mismatch")
    return [bytes(payload[byte_index * count + packet_index]
                  for byte_index in range(108))
            for packet_index in range(count)]


def encode_vpb1(packets):
    """Build a VPB1 block for independent arbitrary-payload decoder checks."""
    count = len(packets)
    payload = bytes(packet[byte_index]
                    for byte_index in range(108) for packet in packets)
    return struct.pack("<4sIII", b"VPB1", count, len(payload), crc32c(payload)) + payload


def decode_vir_packets(data):
    """Reconstruct 108-byte packets from a strictly validated codec-1 VIRC."""
    if len(data) < 32 or data[:4] != VIR_MAGIC:
        raise ValueError("bad VIRC container")
    codec = struct.unpack_from("<H", data, 6)[0]
    if codec == 0:
        raise ValueError("raw VIRC packet codec 0 is unsupported")
    if codec == 2:
        raise ValueError("VPR1 VIRC packet codec 2 is unsupported")
    if codec != 1:
        raise ValueError("unsupported VIRC packet codec %d" % codec)

    layer_count, packet_count = struct.unpack_from("<II", data, 8)
    packet_area = 24 + layer_count * 32
    packet_end = len(data) - 8
    if packet_area > packet_end:
        raise ValueError("truncated VIRC layer table")
    layers = [struct.unpack_from("<III4xQQ", data, 24 + i * 32)
              for i in range(layer_count)]
    packets = []
    cursor = packet_area
    for _, _, count, _, _ in layers:
        if count == 0:
            continue
        if cursor + 16 > packet_end:
            raise ValueError("truncated compact VIRC block header")
        encoded_len = struct.unpack_from("<I", data, cursor + 8)[0]
        end = cursor + 16 + encoded_len
        if end > packet_end:
            raise ValueError("truncated VPB1 byte-plane payload")
        block_packets = decode_vpb1(data[cursor:end])
        if len(block_packets) != count:
            raise ValueError("compact VIRC layer packet count mismatch")
        packets.extend(block_packets)
        cursor = end
    if cursor != packet_end:
        raise ValueError("compact VIRC packet area length mismatch")
    if len(packets) != packet_count:
        raise ValueError("VIRC total packet count mismatch")
    return packets


def decode_stream_layer(event):
    """Decode one stream layer, rejecting legacy hex and every non-VPB1 form."""
    if "packets" in event:
        raise ValueError("legacy packets hex streaming is unsupported")
    if event.get("packet_encoding") != "vir-plane-v1":
        raise ValueError("layer streams require vir-plane-v1 packets_b64")
    try:
        block = base64.b64decode(event["packets_b64"], validate=True)
    except (KeyError, TypeError, binascii.Error) as exc:
        raise ValueError("invalid VPB1 packets_b64") from exc
    return decode_vpb1(block)


def decode_error(decoder, value, message):
    try:
        decoder(value)
    except ValueError as exc:
        return message.lower() in str(exc).lower()
    return False


def packet_block_error(block, message):
    return decode_error(decode_vpb1, block, message)


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def server_env(cli=None):
    """Return a child-only environment; never leak test overrides globally."""
    env = os.environ.copy()
    if cli is None:
        env.pop("VECTRA_CLI", None)
    else:
        env["VECTRA_CLI"] = cli
    return env


def test_missing_cli():
    """A missing release binary must produce JSON 503s, never dropped connections."""
    port = free_port()
    fails = []
    with tempfile.TemporaryFile(mode="w+") as server_log:
        proc = subprocess.Popen([sys.executable, os.path.join(REPO, "tools/serve.py"),
                                 "--port", str(port), "--host", "127.0.0.1"],
                                stdout=subprocess.DEVNULL, stderr=server_log,
                                env=server_env())
        try:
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
                print("FAIL - server did not start")
                return 1

            def check(name, cond):
                print(("ok   - " if cond else "FAIL - ") + name)
                if not cond:
                    fails.append(name)

            st = json.loads(r.read())
            check("missing release CLI reported by status", st.get("ok") is False)
            for attempt in range(2):
                for endpoint in ("/api/slice?default=benchy", "/api/slice/start?default=benchy"):
                    try:
                        c = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
                        c.request("POST", endpoint)
                        r = c.getresponse()
                        payload = json.loads(r.read())
                        check("%s attempt %d -> 503 JSON" % (endpoint, attempt + 1),
                              r.status == 503 and "cargo build --release -p vectra-cli" in payload.get("error", ""))
                    except (OSError, http.client.HTTPException, json.JSONDecodeError) as exc:
                        check("%s attempt %d -> 503 JSON (%s)" % (endpoint, attempt + 1, exc), False)
            server_log.seek(0)
            check("missing CLI requests produce no server traceback", "Traceback" not in server_log.read())
        finally:
            proc.terminate()
            proc.wait(timeout=10)
    return 1 if fails else 0


def test_release_api():
    port = free_port()
    proc = subprocess.Popen([sys.executable, os.path.join(REPO, "tools/serve.py"),
                             "--port", str(port), "--host", "127.0.0.1"],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                            env=server_env())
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
        check("status uses legacy release CLI", st.get("cli") == "target/release/vectra-cli")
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
        try:
            for event in layer_evs:
                decode_stream_layer(event)
            stream_decode_ok = True
        except ValueError as exc:
            print("release streamed VPB1 decode error: %s" % exc)
            stream_decode_ok = False
        check("every release layer uses strict vir-plane-v1 packets_b64 only",
              len(layer_evs) >= 200 and stream_decode_ok
              and all("packets" not in e for e in layer_evs))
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
        check("default cube result uses VPB1 VIRC packet codec 1",
              len(data) >= 8 and struct.unpack_from("<H", data, 6)[0] == 1)

        # blocking slice with gzip: level-1 payload, byte-exact and fast
        # (CLAIM-1150: the gzip default level 9 cost 4839ms on benchy-size
        # output vs 602ms at level 1 for 3% more bytes).
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=300)
        c.request("POST", "/api/slice?name=calibration_cube.stl", body=body,
                  headers={"Content-Type": "application/octet-stream",
                           "Content-Length": str(len(body)),
                           "Accept-Encoding": "gzip"})
        r = c.getresponse()
        wire = r.read()
        check("POST /api/slice gzip -> 200 with gzip content encoding",
              r.status == 200 and r.getheader("Content-Encoding") == "gzip")
        try:
            raw = gzip.decompress(wire)
        except OSError:
            raw = b""
        check("gzip blocking result decompresses to VIRC .vir", raw[:4] == VIR_MAGIC)
        check("gzip blocking result is the deterministic level-1 payload",
              bool(raw) and wire == gzip.compress(raw, compresslevel=1, mtime=0))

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

        # result path with gzip: poll the cube job to completion, then fetch
        # compressed (this is the phone Slice-button path, CLAIM-1150).
        cube_job = start_j.get("job")
        check("cube job id present for gzip result probe", bool(cube_job))
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=120)
        c.request("GET", "/api/slice/progress?job=" + cube_job)
        r = c.getresponse()
        terminal = None
        deadline = time.time() + 110
        while time.time() < deadline:
            line = r.readline()
            if not line:
                break
            line = line.strip()
            if line.startswith(b"data: "):
                ev = json.loads(line[6:])
                if ev.get("event") in ("complete", "error"):
                    terminal = ev
                    break
        r.read()
        check("cube job reached complete over progress",
              terminal is not None and terminal.get("event") == "complete")
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
        c.request("GET", "/api/slice/result?job=" + cube_job,
                  headers={"Accept-Encoding": "gzip"})
        r = c.getresponse()
        wire = r.read()
        check("GET /api/slice/result gzip -> 200 with gzip content encoding",
              r.status == 200 and r.getheader("Content-Encoding") == "gzip")
        try:
            raw = gzip.decompress(wire)
        except OSError:
            raw = b""
        check("gzip slice/result decompresses to VIRC .vir", raw[:4] == VIR_MAGIC)
        check("slice/result gzip is the deterministic level-1 payload",
              bool(raw) and wire == gzip.compress(raw, compresslevel=1, mtime=0))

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
    print("PASS: serve.py release/VPB1 slice API")
    return 0


def test_vpb1_api():
    """Exercise VPB1-only storage and streaming on the debug slicer."""
    port = free_port()
    proc = subprocess.Popen([sys.executable, os.path.join(REPO, "tools/serve.py"),
                             "--port", str(port), "--host", "127.0.0.1"],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                            env=server_env(DEBUG_CLI))
    fails = []
    try:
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
            print("FAIL - debug-override server did not start")
            return 1

        def check(name, cond):
            print(("ok   - " if cond else "FAIL - ") + name)
            if not cond:
                fails.append(name)

        st = json.loads(r.read())
        check("VPB1 server selects debug CLI through child-only VECTRA_CLI",
              st.get("ok") is True and st.get("cli") == "target/debug/vectra-cli")

        c = http.client.HTTPConnection("127.0.0.1", port, timeout=300)
        c.request("POST", "/api/slice?model=calibration_cube")
        r = c.getresponse()
        compact_cube = r.read()
        check("default debug cube -> 200 uncompressed VPB1 VIRC codec 1",
              r.status == 200 and r.getheader("Content-Encoding") is None
              and len(compact_cube) >= 8 and compact_cube[:4] == VIR_MAGIC
              and struct.unpack_from("<H", compact_cube, 6)[0] == 1)
        try:
            compact_packets = decode_vir_packets(compact_cube)
            packet_decode_ok = True
        except (ValueError, struct.error) as exc:
            print("VPB1 packet decode error: %s" % exc)
            compact_packets, packet_decode_ok = [], False
        check("default debug cube decodes as a valid nonempty VPB1 packet stream",
              packet_decode_ok and bool(compact_packets))

        c = http.client.HTTPConnection("127.0.0.1", port, timeout=300)
        c.request("POST", "/api/slice?model=calibration_cube&packet_blocks=1",
                  headers={"Accept-Encoding": "gzip"})
        r = c.getresponse()
        compact_wire = r.read()
        check("packet_blocks query remains ordinary gzip VPB1 response",
              r.status == 200 and r.getheader("Content-Encoding") == "gzip")
        try:
            packet_blocks_cube = gzip.decompress(compact_wire)
        except (OSError, EOFError):
            packet_blocks_cube = b""
        check("packet_blocks=1 is ignored and returns identical codec-1 VIRC",
              packet_blocks_cube == compact_cube)

        c = http.client.HTTPConnection("127.0.0.1", port, timeout=300)
        c.request("POST", "/api/slice?model=calibration_cube&packet_rle=1")
        r = c.getresponse()
        packet_rle_cube = r.read()
        check("packet_rle=1 is ignored and returns identical codec-1 VIRC",
              r.status == 200 and packet_rle_cube == compact_cube)

        arbitrary_packets = [bytes((packet_index * 37 + byte_index * 11) & 0xFF
                                   for byte_index in range(108))
                             for packet_index in range(3)]
        arbitrary_block = encode_vpb1(arbitrary_packets)
        check("VPB1 decoder preserves arbitrary packet payload bytes",
              decode_vpb1(arbitrary_block) == arbitrary_packets)
        check("VPB1 decoder accepts a canonical empty block",
              decode_vpb1(encode_vpb1([])) == [])
        check("truncated VPB1 header rejected", packet_block_error(arbitrary_block[:15], "truncated"))
        check("truncated VPB1 payload rejected", packet_block_error(arbitrary_block[:-1], "truncated"))
        bad_magic = bytearray(arbitrary_block)
        bad_magic[0] ^= 1
        check("corrupt VPB1 magic rejected", packet_block_error(bytes(bad_magic), "magic"))
        bad_count = bytearray(arbitrary_block)
        struct.pack_into("<I", bad_count, 4, struct.unpack_from("<I", bad_count, 4)[0] + 1)
        check("inconsistent VPB1 packet count rejected", packet_block_error(bytes(bad_count), "length"))
        bad_length = bytearray(arbitrary_block)
        struct.pack_into("<I", bad_length, 8, struct.unpack_from("<I", bad_length, 8)[0] + 1)
        check("inconsistent VPB1 encoded length rejected", packet_block_error(bytes(bad_length), "length"))
        bad_crc = bytearray(arbitrary_block)
        bad_crc[-1] ^= 0x80
        check("corrupt VPB1 payload CRC32C rejected", packet_block_error(bytes(bad_crc), "crc32c"))
        check("trailing bytes after VPB1 block rejected", packet_block_error(arbitrary_block + b"x", "trailing"))
        for codec, label in ((0, "raw codec 0"), (2, "VPR1 codec 2"), (3, "unknown codec 3")):
            rejected = bytearray(compact_cube)
            if len(rejected) >= 8:
                struct.pack_into("<H", rejected, 6, codec)
            check("VIRC decoder explicitly rejects " + label,
                  decode_error(decode_vir_packets, bytes(rejected), "codec %d" % codec))
        check("stream decoder explicitly rejects legacy packets hex",
              decode_error(decode_stream_layer, {"packets": ["00" * 108]}, "legacy packets hex"))

        c = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
        c.request("POST", "/api/slice/start?model=calibration_cube&packet_blocks=0&packet_rle=1")
        r = c.getresponse()
        compact_start = json.loads(r.read())
        compact_job = compact_start.get("job")
        check("POST with legacy codec queries still starts VPB1 debug cube job",
              r.status == 200 and bool(compact_job))

        compact_events = []
        sse_decode_ok = False
        if compact_job:
            c = http.client.HTTPConnection("127.0.0.1", port, timeout=SLICE_TIMEOUT)
            c.request("GET", "/api/slice/progress?job=%s&gzip=1" % compact_job,
                      headers={"Accept-Encoding": "gzip"})
            r = c.getresponse()
            compact_sse_wire = r.read()
            check("optimized gzip SSE -> 200 with gzip content encoding",
                  r.status == 200 and r.getheader("Content-Encoding") == "gzip"
                  and "text/event-stream" in (r.getheader("Content-Type") or ""))
            try:
                compact_sse = gzip.decompress(compact_sse_wire)
                compact_events = [json.loads(line[6:]) for line in compact_sse.splitlines()
                                  if line.startswith(b"data: ")]
                sse_decode_ok = True
            except (OSError, EOFError, ValueError, json.JSONDecodeError) as exc:
                print("gzip SSE decode error: %s" % exc)
        check("gzip SSE decompresses to complete JSON event stream",
              sse_decode_ok and compact_events and compact_events[-1].get("event") == "complete")
        compact_layers = [e for e in compact_events if e.get("event") == "layer"]
        check("VPB1 cube streams 88 layers: 87 packet-bearing + one empty contour",
              len(compact_layers) == 88
              and all(e.get("total_layers") == 88 for e in compact_layers))
        check("every layer uses vir-plane-v1 packets_b64 and never legacy packets hex",
              len(compact_layers) == 88 and all(e.get("packet_encoding") == "vir-plane-v1"
                                                 and isinstance(e.get("packets_b64"), str)
                                                 and "packets" not in e for e in compact_layers))

        streamed_packets = []
        empty_layers = []
        blocks_valid = True
        for event in compact_layers:
            try:
                layer_packets = decode_stream_layer(event)
                if not layer_packets:
                    empty_layers.append(event)
                streamed_packets.extend(layer_packets)
            except (ValueError, binascii.Error) as exc:
                print("streamed VPB1 decode error: %s" % exc)
                blocks_valid = False
                break
        check("every streamed VPB1 block has strict magic/count/length/CRC and exact bounds",
              blocks_valid and len(compact_layers) == 88)
        check("empty layer 87 of 88 carries a valid empty VPB1 block",
              len(empty_layers) == 1 and empty_layers[0].get("layer") == 87
              and empty_layers[0].get("total_layers") == 88)
        check("streamed VPB1 packets equal compact result packets bit-for-bit",
              blocks_valid and streamed_packets == compact_packets)

        if compact_job:
            # EventSource may automatically send Accept-Encoding:gzip. Without
            # the explicit gzip=1 query, progress must remain plain SSE bytes.
            c = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
            c.request("GET", "/api/slice/progress?job=" + compact_job,
                      headers={"Accept-Encoding": "gzip"})
            r = c.getresponse()
            plain_sse = r.read()
            check("SSE stays byte-compatible without explicit gzip=1",
                  r.status == 200 and r.getheader("Content-Encoding") is None
                  and plain_sse.startswith(b"data: "))

            c = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
            c.request("GET", "/api/slice/result?job=" + compact_job,
                      headers={"Accept-Encoding": "gzip"})
            r = c.getresponse()
            compact_result_wire = r.read()
            check("optimized job result -> 200 gzip compact VIRC",
                  r.status == 200 and r.getheader("Content-Encoding") == "gzip")
            try:
                compact_result = gzip.decompress(compact_result_wire)
                result_packets = decode_vir_packets(compact_result)
            except (OSError, EOFError, ValueError, struct.error):
                result_packets = []
            check("optimized streamed/result packet decode is bit-exact",
                  bool(result_packets) and result_packets == streamed_packets)
    finally:
        proc.terminate()
        proc.wait(timeout=10)

    if fails:
        print("%d VPB1 check(s) failed" % len(fails))
        return 1
    print("PASS: serve.py debug/VPB1 slice API")
    return 0


def main():
    result = 0
    if os.path.isfile(RELEASE_CLI):
        try:
            result |= test_release_api()
        except Exception as exc:  # keep debug coverage independent of stale release behavior
            print("FAIL - release/VPB1 test aborted: %s" % exc)
            result = 1
    else:
        print("release CLI missing; running isolated missing-release checks")
        result |= test_missing_cli()

    if os.path.isfile(DEBUG_CLI):
        try:
            result |= test_vpb1_api()
        except Exception as exc:
            print("FAIL - debug/VPB1 test aborted (binary may be stale): %s" % exc)
            result = 1
    else:
        print("FAIL - debug CLI missing: %s; VPB1 coverage cannot run" % DEBUG_CLI)
        result = 1

    if result == 0:
        print("PASS: serve.py slice API (release/VPB1 + debug/VPB1)")
    return result


if __name__ == "__main__":
    sys.exit(main())
