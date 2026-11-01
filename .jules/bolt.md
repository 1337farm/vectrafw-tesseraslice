## 2024-05-15 - Tessera Slicer Modulo Arithmetic in Loops
**Learning:** In 'tessera-slicer' geometry algorithms, using modulo arithmetic (e.g., '(i + 1) % n') in tight polygon processing loops is a codebase-specific performance pattern to avoid.
**Action:** Unroll loops, use conditional branch comparisons for bounds (e.g., `if i + 1 == n { 0 } else { i + 1 }`), and carry over state (such as edge vectors, lengths, and normals) from the previous iteration to eliminate redundant and expensive computations like 'sqrt_f64'.
