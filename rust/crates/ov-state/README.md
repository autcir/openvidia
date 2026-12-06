# ov-state

Rust port of `openvidia/proxy_state.py`, `openvidia/embedding_cache.py` and
`openvidia/redis_sync.py`, bridged with PyO3.

`rust-anything bridge` refuses all three units (the package imports `fastapi`, which has no
Rust equivalent), so this crate is hand-written on the wave-0 template; `src/pyconv.rs`,
`src/pynum.rs` and `src/js.rs` are the generated helper modules it reuses.

The port keeps every constant and every branch of the Python modules. Time is an explicit
`now` (seconds since the Unix epoch) so the logic is deterministic; the asyncio loop, the SSE
listener set and the Redis client loop stay in the PyO3/application layer. `RedisSync` and the
`redis` feature keep the seam for cross-node sync but do not open a network connection in this
wave.

## Classes

- `KeyState` (`openvidia/proxy_state.py:81`)
- `KeyCooldown` (`openvidia/proxy_state.py:113`)
- `RpmTracker` (`openvidia/proxy_state.py:135`)
- `KeyUsage` (`openvidia/proxy_state.py:191`)
- `KeyModelHealth` (`openvidia/proxy_state.py:202`)
- `ModelHealth` (`openvidia/proxy_state.py:246`)
- `ProxyStats` (`openvidia/proxy_state.py:339`)
- `ProxyState` (`openvidia/proxy_state.py:365`)
- `EmbeddingCache` (`openvidia/embedding_cache.py:16`)
- `RedisSync` (`openvidia/redis_sync.py:23`)

## Loop

```sh
rust-anything record .   # record what the Python code does
rust-anything build .    # build the PyO3 module
rust-anything diff .     # run the recorded cases against Rust
rust-anything shadow .   # run both in the app, log mismatches
rust-anything gate .     # fmt, clippy, tests, unsafe, API, diff
```
