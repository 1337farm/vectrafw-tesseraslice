## 2026-10-27 - [Log Injection & DoS in Viewer API]
**Vulnerability:** Unbounded JSON payload processing in `/api/log-error`
**Learning:** `/api/log-error` ingested unbounded payloads up to memory limits and appended them to an unbounded (or too large) ring buffer. Furthermore, the contents weren't escaped before being sent via `/api/errors`, creating a potential XSS/Log-injection vector.
**Prevention:** Bound input lengths via `Content-Length`, limit the size of ring buffers, recursively truncate strings in unstructured JSON inputs, and HTML-escape them at the boundary.
