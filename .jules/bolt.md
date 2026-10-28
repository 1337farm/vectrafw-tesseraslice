## 2024-03-01 - Optimizing String Tag Sorting
**Learning:** Using `String::starts_with` inside a hot loop is slower than using `as_bytes().starts_with()` on the byte slices, especially for static string roles.
**Action:** Always prefer `as_bytes().starts_with(b"...")` over standard Unicode string matching (`.starts_with()`) when doing fast string prefix checks inside tight loops, to avoid Unicode checking overhead.
