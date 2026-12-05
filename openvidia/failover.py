"""Honest model failover: who may replace whom, and how a swap is reported.

OpenCode, Codex and Claude Code show the model the user picked. If the proxy
quietly answers with a weaker one, the user keeps trusting output that came
from a model they never chose. Two rules follow:

1. A request is only moved to a model of the same quality class or higher, or
   to an explicit per-model list (``per_model[<model>].fallback_to``). When
   neither yields a target the caller answers 503 with ``Retry-After`` and the
   client retries by itself.
2. Every swap is visible: response headers, the ``model`` field the upstream
   reports, and one line in ``failover.jsonl``.
"""

from __future__ import annotations

import fnmatch
import json
import re
import time
from dataclasses import dataclass
from datetime import UTC, datetime
from pathlib import Path

from . import config

# Quality classes, weakest first. A fallback must rank at or above the model it
# replaces, so the order below is the whole policy.
CLASS_RANK: dict[str, int] = {"small": 0, "fast": 1, "strong": 2, "frontier": 3}

# Built-in classes by model id, first match wins, so the specific patterns come
# first. This is a conservative starting point, not a benchmark: anything it
# does not know is "unknown" and is never swapped implicitly. Users override or
# extend it with ``model_classes`` in model_options.json.
_NAME_RULES: tuple[tuple[str, str], ...] = (
    ("*-small*", "small"),
    ("*-mini*", "small"),
    ("*-nano*", "small"),
    ("*-tiny*", "small"),
    ("*-xs-*", "small"),
    ("*-xs", "small"),
    ("*-flash*", "fast"),
    ("*-lite*", "fast"),
    ("*-fast*", "fast"),
    ("moonshotai/kimi-*", "frontier"),
    ("z-ai/glm-*", "frontier"),
    ("nvidia/nemotron-*-ultra*", "frontier"),
    ("mistralai/mistral-large*", "frontier"),
    ("deepseek-ai/deepseek-v*", "frontier"),
    ("minimaxai/minimax-m*", "frontier"),
    ("nvidia/nemotron-*-super*", "strong"),
    ("stepfun-ai/*", "strong"),
    ("openai/gpt-oss-*", "strong"),
    ("qwen/*", "strong"),
)
# Dense checkpoints up to ~32B parameters ("-8b", "-27b-it"); "-a12b" (active
# parameters of a large mixture) is preceded by "a", so it does not match.
_SMALL_PARAMS = re.compile(r"-(\d|[12]\d|3[0-2])b(?:-|$)")

# Seconds a client is told to wait after a queue deadline. NVIDIA queues drain
# in seconds to a minute; a short value lets the client retry soon.
QUEUE_RETRY_AFTER_S = 15

REASONS = ("queue", "circuit", "rotation")

_LOG_NAME = "failover.jsonl"
_LOG_MAX_BYTES = 1_000_000


@dataclass(frozen=True)
class Failover:
    """One model swap: what the client asked for and what answers instead."""

    requested: str
    served: str
    reason: str  # one of REASONS

    def headers(self) -> dict[str, str]:
        return {
            "X-OpenVidia-Served-Model": self.served,
            "X-OpenVidia-Failover": f"{self.requested} -> {self.served}; motivo={self.reason}",
        }


def served_headers(model: str, failover: Failover | None = None) -> dict[str, str]:
    """Headers naming the model that answers, plus the swap when there was one."""
    if failover is not None:
        return failover.headers()
    return {"X-OpenVidia-Served-Model": model} if model else {}


# ── Classes ────────────────────────────────────────────────────────────


def model_class(model: str, opts: dict | None = None) -> str | None:
    """Quality class of ``model``, or None when it is not known."""
    opts = opts if opts is not None else config.model_options()
    configured = (opts.get("model_classes") or {}).get(model)
    if configured in CLASS_RANK:
        return configured
    name = model.lower()
    for pattern, cls in _NAME_RULES:
        if fnmatch.fnmatchcase(name, pattern):
            return cls
    if _SMALL_PARAMS.search(name):
        return "small"
    return None


def _rank(model: str, opts: dict) -> int | None:
    cls = model_class(model, opts)
    return CLASS_RANK[cls] if cls else None


def explicit_targets(opts: dict, model: str) -> list[str] | None:
    """The user's ordered ``fallback_to`` list for ``model``, or None if unset."""
    raw = ((opts.get("per_model") or {}).get(model) or {}).get("fallback_to")
    if raw is None:
        return None
    if not isinstance(raw, list):
        return []
    return [m for m in raw if isinstance(m, str) and config.is_valid_model_id(m)]


# ── Choosing a target ──────────────────────────────────────────────────

_PREFERRED = "nvidia/nemotron-3-ultra-550b-a55b"


def get_fallback_model(state, requested_model: str, validations=None) -> str | None:
    """Pick the model that may replace ``requested_model``, or None.

    With ``per_model[<m>].fallback_to`` set, only that list is used, in order.
    Otherwise the candidates are the starred presets and the models with
    passing tool validations, restricted to a class at or above the requested
    one. A model of unknown class never replaces or is replaced implicitly.
    """
    from .model_validation import ValidationStore

    opts = config.model_options()

    def usable(m: str) -> bool:
        return m != requested_model and not state.is_model_circuit_open(m)

    explicit = explicit_targets(opts, requested_model)
    if explicit is not None:
        return next((m for m in explicit if usable(m)), None)

    floor = _rank(requested_model, opts)
    if floor is None:
        return None

    def allowed(m: str) -> bool:
        rank = _rank(m, opts)
        return usable(m) and rank is not None and rank >= floor

    for m in config.load_saved_presets():
        if allowed(m):
            return m

    store = validations if validations is not None else ValidationStore()
    passed = {m: row for m, row in store.load().items() if row.get("status") == "passed"}
    if _PREFERRED in passed and allowed(_PREFERRED):
        return _PREFERRED
    return next((m for m in passed if allowed(m)), None)


def fallback_allowed(requested_model: str, strict_header: str | None) -> bool:
    """Whether the user's settings permit any model swap for this request."""
    if strict_header == "1":
        return False
    opts = config.model_options()
    per = (opts.get("per_model") or {}).get(requested_model, {})
    return per.get("fallback", opts.get("fallback", "off")) != "off"


# ── Waiting hints ──────────────────────────────────────────────────────


def circuit_retry_after(state, model: str) -> int:
    """Seconds until the circuit breaker lets ``model`` try again."""
    health = state.model_health.get(model)
    if health is None or not health.circuit_opened_at:
        return QUEUE_RETRY_AFTER_S
    left = health.CIRCUIT_RESET_AFTER - (time.time() - health.circuit_opened_at)
    return max(1, int(left) + 1)


def queue_message(model: str, retry_after: int = QUEUE_RETRY_AFTER_S) -> str:
    return f"{model} is queued on NVIDIA (queue deadline reached); retry in {retry_after} seconds"


def circuit_message(model: str, retry_after: int, reason: str) -> str:
    return f"{model} is down (circuit open), {reason}; retry in {retry_after} seconds"


# ── Log ────────────────────────────────────────────────────────────────


def log_path() -> Path:
    return config.data_dir() / _LOG_NAME


def record_failover(swap: Failover) -> None:
    """Append one line per served swap. Never raises: logging must not fail a request."""
    row = {
        "ts": datetime.now(UTC).isoformat(timespec="seconds"),
        "requested": swap.requested,
        "served": swap.served,
        "reason": swap.reason,
    }
    path = log_path()
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        if path.exists() and path.stat().st_size > _LOG_MAX_BYTES:
            path.replace(path.with_suffix(".jsonl.1"))
        with path.open("a", encoding="utf-8") as fh:
            fh.write(json.dumps(row) + "\n")
    except OSError:
        pass


def recent_counts(hours: float = 24.0) -> dict[str, int]:
    """Swaps per requested model over the last ``hours`` hours."""
    path = log_path()
    cutoff = time.time() - hours * 3600
    counts: dict[str, int] = {}
    try:
        lines = path.read_text(encoding="utf-8").splitlines()
    except OSError:
        return counts
    for line in lines:
        try:
            row = json.loads(line)
            when = datetime.fromisoformat(row["ts"]).timestamp()
            model = row["requested"]
        except (ValueError, KeyError, TypeError):
            continue
        if when >= cutoff and isinstance(model, str):
            counts[model] = counts.get(model, 0) + 1
    return counts
