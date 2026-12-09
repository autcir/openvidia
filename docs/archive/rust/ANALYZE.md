# Rust migration plan: openvidia-rust (Python)

1 packages, 27 source files (9409 lines), 33 test files, 0 UI files, grouped into 2 units.

| Ready | Caution | Blocked | Keep in source language |
| ---: | ---: | ---: | ---: |
| 1 | 0 | 1 | 0 |

## Start here

Best first ports: safe to port (readiness) and worth porting (loops and string work, tests, size).

| # | Unit | Lines | Priority | Readiness | Tests | Bridge | Main risks |
| ---: | --- | ---: | ---: | ---: | ---: | --- | --- |
| 1 | `scripts/` | 353 | 63 | 80 | 0 | PyO3 | Hash iteration order (2); Dynamic typing (1); Class inheritance (1) |

### `scripts/`

353 lines in 3 files, wave 1, priority 63, readiness 80, bridge **PyO3**.

- Hash iteration order x2: `scripts/check_catalog.py:17`, `scripts/check_catalog.py:18`
- Dynamic typing x1: `scripts/check_automation.py:81`
- Class inheritance x1: `scripts/check_automation.py:15`
- Exceptions x18: `scripts/check_automation.py:20`, `scripts/check_automation.py:25`, `scripts/check_automation.py:27`
- Number semantics x3: `scripts/check_automation.py:41`, `scripts/check_automation.py:59`, `scripts/openvidia_mcp.py:71`

## Order by package

Packages come after the workspace packages they use. Inside a package, port by wave: a unit's imports are in earlier waves.

### 1. openvidia (`.`, portable, 33 test files)

| Wave | Unit | Status | Lines | Readiness | Bridge | Main risks |
| ---: | --- | --- | ---: | ---: | --- | --- |
| 0 | `openvidia/` | blocked | 9056 | 0 | PyO3 | String offsets and slicing (70); Hash iteration order (26) |
| 1 | `scripts/` | ready | 353 | 80 | PyO3 | Hash iteration order (2); Dynamic typing (1) |

## PyPI dependencies

| Package | Units | Rust | Fit | Note |
| --- | ---: | --- | --- | --- |
| `fastapi` | 1 | - | none | Web framework: keep the app in Python. |
| `starlette` | 1 | - | none | Web framework: keep the app in Python. |
| `pyqt6` | 1 | ? | unknown |  |
| `redis` | 1 | ? | unknown |  |
| `tomlkit` | 1 | ? | unknown |  |
| `uvicorn` | 1 | ? | unknown |  |
| `webview` | 1 | ? | unknown |  |
| `httpx` | 2 | reqwest | good |  |

## Blocked

- `openvidia/`: `fastapi` has no Rust equivalent.

## Risk guide

- **String offsets and slicing** (High): JS indexes strings in UTF-16 code units, Rust in UTF-8 bytes. Offsets that cross the boundary must be converted, or non-ASCII text gets wrong ranges silently.
- **Dynamic typing** (Medium): Values whose shape is checked at runtime need an explicit Rust enum or `serde_json::Value`.
- **Exceptions** (Low): Thrown errors become `Result`. Errors crossing the bridge must map back to the same JS error shape.
- **Async and promises** (Medium): Promises become futures. Bridge with napi-rs `async fn` or `wasm-bindgen-futures`, or keep the async shell in JS and port the sync core.
- **Generators** (Medium): Lazy generators become iterators, or return a collected Vec across the bridge.
- **Class inheritance** (Medium): Class hierarchies become traits plus composition; `instanceof` checks become enums.
- **Reflection and prototypes** (Medium): Proxy, Reflect, Symbol and prototype tricks need a redesign, not a translation.
- **Number semantics** (Low): JS numbers are f64; bitwise ops truncate to i32; parseInt is lenient. Pick Rust integer types deliberately. Printing differs: `${n}` gives `1e+21`, `1e-7` and `0` for -0 where Rust's `{}` does not, so use `js::number_to_string`. `Math.round` rounds halves up (-2.5 gives -2), Rust's `round` away from zero: use `js::math_round`. `toFixed` rounds exact halves up ((2.5).toFixed(0) is "3"), Rust's `{:.0}` to even.
- **Division and modulo** (Medium): Python `//` and `%` floor toward negative infinity; Rust `/` and `%` truncate: use `div_euclid`/`rem_euclid` or explicit floor math. C division by zero is undefined.
- **Hash iteration order** (High): Set and map iteration order comes from the source language's hash function. A port cannot reproduce it: sort before output, or make the order part of the contract.
- **Concurrency** (Medium): Threads, goroutines and locks need a design in Rust (channels, Send/Sync), not a line-by-line translation; keep concurrency in the caller where possible.
