## 2026-10-27 - [Log Injection & DoS in Viewer API]
**Vulnerability:** Unbounded JSON payload processing in `/api/log-error`
**Learning:** `/api/log-error` ingested unbounded payloads up to memory limits and appended them to an unbounded (or too large) ring buffer. Furthermore, the contents weren't escaped before being sent via `/api/errors`, creating a potential XSS/Log-injection vector.
**Prevention:** Bound input lengths via `Content-Length`, limit the size of ring buffers, recursively truncate strings in unstructured JSON inputs, and HTML-escape them at the boundary.

## 2026-10-29 - Missing Rate Limiting on Expensive Endpoints
**Vulnerability:** The `/api/slice` and `/api/slice-stream` endpoints run heavy local subprocesses, exposing the server to application-level DoS since they could be repeatedly triggered without restriction.
**Learning:** Heavy, unauthenticated endpoints in an internal viewer tool like `viewer/server.py` often overlook rate limiting. Without a reverse proxy, the python `http.server` is entirely exposed to resource exhaustion.
**Prevention:** Always implement basic rate limiting (e.g., using an IP-tracked dictionary `IP_REQUEST_TIMES`) for API endpoints that spawn heavy OS processes, and return `429 Too Many Requests`.
