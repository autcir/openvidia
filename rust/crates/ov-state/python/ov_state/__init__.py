"""Rust port of `openvidia/proxy_state.py`, `embedding_cache.py` and `redis_sync.py`.

The deterministic classes are thin Python wrappers over the native state in
`_native.NativeState`; they keep the original constructor and method names so the port can be
replayed against the recorded behavior. The native crate keeps every constant and branch; the
asyncio loop, SSE listener set and the Redis client loop stay out of this wave.
"""

from __future__ import annotations

from . import _native

import json as _json

__all__ = [
    "KeyCooldown",
    "KeyModelHealth",
    "ModelHealth",
    "ProxyStats",
    "ProxyState",
    "RpmTracker",
    "EmbeddingCache",
    "RedisSync",
]

MAX_RPM = 28
RPM_WINDOW = 60.0


_BIG = 2 ** 53


def _enc(v):
    """JSON transport for arguments, matching the harness: JSON has no NaN, Infinity,
    -0.0, big ints or bytes, so those travel as markers and `src/lib.rs` decodes them."""
    if v is None or isinstance(v, (bool, str)):
        return v
    if isinstance(v, int):
        return v if -_BIG <= v <= _BIG else {"$int": str(v)}
    if isinstance(v, float):
        if v != v:
            return {"$num": "NaN"}
        if v == float("inf"):
            return {"$num": "Infinity"}
        if v == float("-inf"):
            return {"$num": "-Infinity"}
        if v == 0 and str(v)[0] == "-":
            return {"$num": "-0"}
        return v
    if isinstance(v, (bytes, bytearray)):
        return {"$bytes": list(v)}
    if isinstance(v, list):
        return [_enc(x) for x in v]
    if isinstance(v, tuple):
        return {"$tuple": [_enc(x) for x in v]}
    if isinstance(v, dict):
        return {k: _enc(x) for k, x in v.items()}
    return {"$repr": repr(v)}


def _dec(v):
    if isinstance(v, list):
        return [_dec(x) for x in v]
    if not isinstance(v, dict):
        return v
    if len(v) == 1:
        (key, inner), = v.items()
        if key == "$tuple":
            return tuple(_dec(x) for x in inner)
        if key == "$bytes":
            return bytes(inner)
        if key == "$num":
            return {
                "NaN": float("nan"),
                "Infinity": float("inf"),
                "-Infinity": float("-inf"),
                "-0": -0.0,
            }[inner]
        if key == "$float":
            return float(inner)
        if key == "$int":
            return int(inner)
    return {k: _dec(x) for k, x in v.items()}


def _invoke(state, method, args):
    payload = _json.dumps([_enc(a) for a in args])
    return _dec(_json.loads(state.call(method, payload)))


class _State:
    _class = ""

    def _init(self, ctor, log_cb=None):
        payload = _json.dumps([_enc(v) for v in ctor])
        self._s = _native.NativeState.create(self._class, payload, log_cb)


class RpmTracker(_State):
    _class = "RpmTracker"

    def __init__(self, window: float = RPM_WINDOW, max_rpm: int = 0):
        self._init([window, max_rpm])

    def learn_from_retry_after(self, retry_after_s):
        return _invoke(self._s, "learn_from_retry_after", [retry_after_s])

    def record(self):
        return _invoke(self._s, "record", [])

    def count(self):
        return _invoke(self._s, "count", [])

    def can_send(self, max_rpm=MAX_RPM):
        return _invoke(self._s, "can_send", [max_rpm])


class KeyModelHealth(_State):
    _class = "KeyModelHealth"

    def __init__(self):
        self._init([])

    def score(self):
        return _invoke(self._s, "score", [])

    def as_dict(self):
        return _invoke(self._s, "as_dict", [])


class ModelHealth(_State):
    _class = "ModelHealth"

    def __init__(self):
        self._init([])

    def record_failure(self):
        return _invoke(self._s, "record_failure", [])

    def record_success_reset(self):
        return _invoke(self._s, "record_success_reset", [])

    def as_dict(self):
        return _invoke(self._s, "as_dict", [])


class ProxyStats(_State):
    _class = "ProxyStats"

    def __init__(self, current_index: int = 0):
        self._init([current_index])

    def record_key_usage(self, key, ok=True, error=""):
        return _invoke(self._s, "record_key_usage", [key, ok, error])

class ProxyState(_State):
    _class = "ProxyState"

    def __init__(self, keys, stats, log_cb, port: int = 1919, redis_sync=None):
        # `stats` is kept for signature compatibility: no recordable method reads it, and the
        # native port owns its own counters. `log_cb` is passed through because the original
        # raises `TypeError` from inside the method that logs when it is `None`.
        self._init([list(keys), port, redis_sync is not None], log_cb)

    def set_cooldown(self, key, reason="", duration=30.0, status=0):
        return _invoke(self._s, "set_cooldown", [key, reason, duration, status])

    def is_key_on_cooldown(self, key):
        return _invoke(self._s, "is_key_on_cooldown", [key])

    def cooldown_remaining(self, key):
        return _invoke(self._s, "cooldown_remaining", [key])

    def cooldown_reason(self, key):
        return _invoke(self._s, "cooldown_reason", [key])

    def cooldown_status(self, key):
        return _invoke(self._s, "cooldown_status", [key])

    def clear_cooldown(self, key):
        return _invoke(self._s, "clear_cooldown", [key])

    def note_rate_limited(self, key):
        return _invoke(self._s, "note_rate_limited", [key])

    def is_pool_throttled(self):
        return _invoke(self._s, "is_pool_throttled", [])

    def pool_throttle_remaining(self):
        return _invoke(self._s, "pool_throttle_remaining", [])

    def record_request(self, key):
        return _invoke(self._s, "record_request", [key])

    def key_rpm(self, key):
        return _invoke(self._s, "key_rpm", [key])

    def key_can_send_rpm(self, key):
        return _invoke(self._s, "key_can_send_rpm", [key])

    def begin_in_flight(self, key):
        return _invoke(self._s, "begin_in_flight", [key])

    def end_in_flight(self, key):
        return _invoke(self._s, "end_in_flight", [key])

    def is_key_healthy(self, key):
        return _invoke(self._s, "is_key_healthy", [key])

    def count_live_candidates(self):
        return tuple(_invoke(self._s, "count_live_candidates", []))

    def decay_stale_failures(self, older_than=180.0):
        return _invoke(self._s, "decay_stale_failures", [older_than])

    def key_cooldown_info(self, key):
        return tuple(_invoke(self._s, "key_cooldown_info", [key]))

    def mark_key_failed(self, key, status=0, retry_after=None, error_body=None):
        return _invoke(self._s, "mark_key_failed", [key, status, retry_after, error_body])

    def restore_key(self, key, *, rehab_rpm=True):
        # `rehab_rpm` is keyword-only in the original; the recordable call passes one argument.
        return _invoke(self._s, "restore_key", [key])

    def key_model_score(self, key, model):
        return _invoke(self._s, "key_model_score", [key, model])

    def is_model_circuit_open(self, model):
        return _invoke(self._s, "is_model_circuit_open", [model])

    def set_upstream_status(self, status, latency_ms=0.0, detail=""):
        return _invoke(self._s, "set_upstream_status", [status, latency_ms, detail])

    def apply_remote_event(self, event):
        return _invoke(self._s, "apply_remote_event", [event])


class EmbeddingCache(_State):
    _class = "EmbeddingCache"

    def __init__(self, max_entries: int = 1000, ttl_s: float = 300.0):
        self._init([max_entries, ttl_s])

    @staticmethod
    def _key(model, inputs):
        state = _native.NativeState.create("EmbeddingCache", "[]")
        return _dec(_json.loads(state.call("_key", _json.dumps([_enc(model), _enc(inputs)]))))

    def get(self, model, inputs):
        out = _invoke(self._s, "get", [model, inputs])
        return None if out is None else bytes.fromhex(out)

    def set(self, model, inputs, body):
        payload = _json.dumps([_enc(model), _enc(inputs), body.hex()])
        return _dec(_json.loads(self._s.call("set", payload)))

    def clear(self):
        return _invoke(self._s, "clear", [])

    def as_dict(self):
        return _invoke(self._s, "as_dict", [])


class RedisSync(_State):
    _class = "RedisSync"

    def __init__(self, url):
        self._init([url, False])

    def broadcast(self, payload):
        return _invoke(self._s, "broadcast", [payload])


class KeyCooldown(_State):
    _class = "KeyCooldown"

    def __init__(self, until: float = 0.0, reason: str = "", status: int = 0):
        self._init([until, reason, status])

    @property
    def remaining(self):
        return _invoke(self._s, "remaining", [])

    @property
    def active(self):
        return _invoke(self._s, "active", [])
