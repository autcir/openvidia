"""Reverse proxy core: catch-all route, key rotation, streaming passthrough."""

from __future__ import annotations

import asyncio
import json
import re
import secrets
import time
from contextlib import asynccontextmanager
from pathlib import Path

import httpx
from fastapi import FastAPI, Request
from fastapi.responses import JSONResponse, Response, StreamingResponse
from starlette.middleware.base import BaseHTTPMiddleware
from starlette.middleware.cors import CORSMiddleware

from . import config
from .anthropic_shim import handle_anthropic_messages
from .catalog import BuildCatalog
from .config import UPSTREAM_BASE
from .embedding_cache import EmbeddingCache
from .failover import (
    QUEUE_RETRY_AFTER_S,
    Failover,
    circuit_message,
    circuit_retry_after,
    fallback_allowed,
    get_fallback_model,
    queue_message,
    recent_counts,
    record_failover,
    served_headers,
)
from .model_validation import ValidationStore
from .provider_fallback import load_provider_configs, try_fallback
from .proxy_state import ProxyState
from .redis_sync import RedisSync
from .responses_shim import (
    _MAX_ROTATE_ATTEMPTS,
    _MIN_LIVE_FRACTION,
    _MODEL_PROBE_TIMEOUT,
    _ROTATE_SEND_TIMEOUT,
    _live_pool_snapshot,
    _rotation_phase,
    _upstream_error_message,
    handle_responses,
)
from .upstream_router import EndpointRouter

MAX_BODY_BYTES = 64 * 1024 * 1024


def default_model(state: ProxyState | None = None) -> str:
    """The model a request runs on when the client sends the ``openvidia`` alias.

    Resolved live, never hardcoded: a pinned model name is a liability the day
    the provider retires it or ships something better, and it silently
    overrides what the user picked in the dashboard. Order: the active
    selection, then the first starred preset. Empty means the user has not
    chosen a model yet, and the caller must say so rather than invent one.
    """
    if state is not None and state.active_model:
        return state.active_model
    try:
        presets = config.load_saved_presets()
    except Exception:  # noqa: BLE001 — model choice must never break a request
        presets = []
    return presets[0] if presets else ""


def _key_model_score(state: ProxyState, key: str) -> float | None:
    """Mean of the per-model scores observed for this key."""
    scores = [h.score() for (k, _model), h in state.key_model_health.items() if k == key]
    if not scores:
        return None
    return round(sum(scores) / len(scores), 2)


STRIPPED_RESPONSE_HEADERS = {
    "content-encoding",
    "transfer-encoding",
    "content-length",
    "connection",
}


async def _chat_stream_bytes(response: httpx.Response):
    """Commit only complete SSE events, preserving their upstream bytes.

    Comments alone do not commit a response. Any data event does, including
    role and tool deltas. Keep an incomplete trailing event buffered so an
    interruption cannot expose malformed JSON ahead of our error event.
    """
    pending = b""
    buffered = bytearray()
    committed = False
    async for chunk in response.aiter_bytes():
        pending += chunk
        while match := re.search(rb"\r?\n\r?\n", pending):
            event, pending = pending[: match.end()], pending[match.end() :]
            buffered.extend(event)
            data = [line[5:].strip() for line in event.splitlines() if line.startswith(b"data:")]
            committed |= bool(data)
            if len(buffered) > MAX_BODY_BYTES:
                raise httpx.RemoteProtocolError("chat stream event exceeds buffer limit")
            if committed:
                yield bytes(buffered)
                buffered.clear()
            if data == [b"[DONE]"]:
                return
        if len(pending) + len(buffered) > MAX_BODY_BYTES:
            raise httpx.RemoteProtocolError("chat stream event exceeds buffer limit")
    raise httpx.RemoteProtocolError("chat stream ended before [DONE]")


async def _prepare_chat_stream(response: httpx.Response):
    """Read until output is safe to commit, while rotation still owns retries."""
    chunks = _chat_stream_bytes(response)
    try:
        first = await anext(chunks)
    except httpx.HTTPError:
        # Keep diagnostics independent of transport exception text (which may
        # contain sensitive URLs), and rotate on pre-output read timeouts too.
        raise httpx.RemoteProtocolError("upstream stream interrupted before output") from None
    response.extensions["openvidia.chat_stream"] = (first, chunks)


async def _response_bytes(response: httpx.Response):
    prepared = response.extensions.get("openvidia.chat_stream")
    if prepared is None:
        async for chunk in response.aiter_bytes():
            yield chunk
    else:
        first, chunks = prepared
        yield first
        async for chunk in chunks:
            yield chunk


def _stream_error(message: str) -> bytes:
    error = {"error": {"message": message, "type": "upstream_error"}}
    # Two newlines also terminate a partially received upstream SSE event.
    return ("\n\ndata: " + json.dumps(error) + "\n\ndata: [DONE]\n\n").encode()


async def _check_key_health(
    client: httpx.AsyncClient, key: str, sem: asyncio.Semaphore | None = None
) -> bool:
    headers = {"Authorization": f"Bearer {key}", "User-Agent": "openvidia/2.0"}
    try:
        if sem is not None:
            async with sem:
                req = client.build_request("GET", UPSTREAM_BASE + "models", headers=headers)
                resp = await client.send(req)
        else:
            req = client.build_request("GET", UPSTREAM_BASE + "models", headers=headers)
            resp = await client.send(req)
        ok = resp.is_success
        await resp.aclose()
        return ok
    except httpx.HTTPError:
        return False


async def _health_check_all(
    state: ProxyState, client: httpx.AsyncClient, force: bool = False
) -> None:
    """Observe metadata reachability without changing inference health.

    GET /models cannot establish inference authentication, quota or worker
    availability. Its success and failure therefore never clear, replace or
    extend inference cooldowns, even during forced probes or concurrent sends.
    Probes are batched behind a semaphore to bound metadata traffic.
    """
    targets: list[str] = []
    for key in state.keys:
        if not force and not state.is_key_on_cooldown(key):
            continue
        # A rate limit is not something GET /v1/models can disprove. That
        # endpoint serves metadata and answers 200 for a key whose
        # chat/completions quota is spent, so probing a 429 cooldown only ever
        # ends it early — and the key goes straight back to being rate-limited.
        # Let 429 cooldowns expire on their own schedule.
        if not force and state.cooldown_status(key) == 429:
            continue
        # A 403/401 means the key is dead (invalid auth). GET /v1/models may
        # still return 200 for some dead keys (NVIDIA's auth check is
        # inconsistent across endpoints), so probing would revive a key that
        # will just 403 again on chat/completions. Let the 3600s cooldown
        # expire naturally.
        if not force and state.cooldown_status(key) in (401, 403):
            continue
        # Skip keys with most of their cooldown left — probe only when nearing expiry.
        if not force and state.cooldown_remaining(key) > 30:
            continue
        targets.append(key)

    if not targets:
        return

    sem = asyncio.Semaphore(5)
    results = await asyncio.gather(
        *(_check_key_health(client, k, sem) for k in targets),
        return_exceptions=True,
    )

    n_unhealthy = sum(1 for key in state.keys if state.is_key_on_cooldown(key))
    state.log_cb(
        f"⚕ metadata probe: {sum(result is True for result in results)}/{len(targets)} reachable"
        + (f", {n_unhealthy} inference cooldowns unchanged" if n_unhealthy else "")
        + "; inference availability must be checked separately"
    )


async def _background_health_check(state: ProxyState, client: httpx.AsyncClient) -> None:
    """Once a minute: age out stale failures, then probe expiring cooldowns.

    The failure decay used to be a second task on its own 60s timer, reaching
    into state._key_states from outside the class to decrement a counter. It
    runs on the same schedule as the health check and belongs with it.

    Note what neither of them does: ping healthy keys. That would spend ~25
    requests a minute across the pool, inflate every key's RPM window, and
    manufacture the 429s this whole module exists to avoid.
    """
    try:
        while True:
            await asyncio.sleep(60)
            state.decay_stale_failures()
            await _health_check_all(state, client)
    except asyncio.CancelledError:
        pass


# ── Upstream (NVIDIA) probe ────────────────────────────────────────────
# A cheap GET /v1/models measures metadata reachability only. It cannot prove
# that inference workers, model-specific quotas or authentication are healthy.
# Results land in state.upstream and are labelled as metadata in the UI.

_UPSTREAM_PROBE_INTERVAL = 30.0
_UPSTREAM_PROBE_TIMEOUT = 8.0
_UPSTREAM_SLOW_MS = 1500.0


async def _probe_upstream(state: ProxyState, client: httpx.AsyncClient) -> None:
    """One metadata reachability probe; not an inference or key-health test."""
    keys = [k for k in state.keys if state.is_key_healthy(k) and state.key_can_send_rpm(k)]
    if not keys:
        state.set_upstream_status("unknown", 0.0, "no healthy key to probe with")
        return
    key = keys[0]
    headers = {"Authorization": f"Bearer {key}", "User-Agent": "openvidia/2.0"}
    t0 = time.monotonic()
    try:
        resp = await client.request(
            "GET",
            UPSTREAM_BASE + "models",
            headers=headers,
            timeout=httpx.Timeout(_UPSTREAM_PROBE_TIMEOUT),
        )
        await resp.aclose()
        latency = (time.monotonic() - t0) * 1000
        if resp.is_success:
            status = "slow" if latency > _UPSTREAM_SLOW_MS else "ok"
            detail = "" if status == "ok" else f"responded in {latency:.0f}ms"
            state.set_upstream_status(status, latency, detail)
        else:
            state.set_upstream_status(
                "down",
                latency,
                f"upstream answered {resp.status_code}",
            )
    except httpx.TimeoutException:
        state.set_upstream_status(
            "down", (time.monotonic() - t0) * 1000, "upstream did not answer within 8s"
        )
    except httpx.HTTPError as e:
        state.set_upstream_status("down", (time.monotonic() - t0) * 1000, f"network error: {e}")


async def _background_upstream_probe(state: ProxyState, client: httpx.AsyncClient) -> None:
    """Every 30s, measure whether NVIDIA model metadata is reachable."""
    try:
        while True:
            await _probe_upstream(state, client)
            await asyncio.sleep(_UPSTREAM_PROBE_INTERVAL)
    except asyncio.CancelledError:
        pass


class BodyLimitMiddleware(BaseHTTPMiddleware):
    async def dispatch(self, request: Request, call_next):
        cl = request.headers.get("content-length")
        if cl is not None:
            try:
                if int(cl) > MAX_BODY_BYTES:
                    return JSONResponse({"error": "payload too large"}, status_code=413)
            except ValueError:
                pass
        return await call_next(request)


# Origins the dashboard itself can be served from. Anything else asking for
# /api/* or /ops/* is a foreign page using the user's browser as a deputy.
LOCAL_ORIGINS = frozenset(f"http://{host}:1919" for host in ("localhost", "127.0.0.1", "[::1]"))

# Host values that legitimately reach a loopback-bound server. A request whose
# Host is a public name resolving to 127.0.0.1 is DNS rebinding, not a user.
LOCAL_HOSTS = frozenset(
    ["localhost", "127.0.0.1", "::1", "[::1]"]
    + [f"{h}:1919" for h in ("localhost", "127.0.0.1", "[::1]")]
)

GUARDED_PREFIXES = ("/api", "/ops")


TOKEN_HEADER = "x-openvidia-token"


class LocalOnlyMiddleware(BaseHTTPMiddleware):
    """Authenticate the control plane, and stop browsers from riding along.

    Two independent checks, because they defend against different attackers:

    * **A token** (``config.control_token``) — the actual authentication.
      Holding it proves the caller could read a 0600 file owned by this user.
      This is what stops a script: header checks alone did not, because any
      non-browser client can send ``Host: localhost:1919`` and walk straight
      in. That was reachable in practice — a ``tailscale serve`` forward on
      this port let every node on the tailnet reveal keys in cleartext and
      stop the proxy. Loopback binding is no defence there either: the
      forwarder connects from 127.0.0.1 on the peer's behalf, so the source
      address says nothing.

    * **Origin / Host** — kept as defence in depth against the browser. A page
      cannot forge either, so even a token that leaked into a URL the user
      pasted somewhere cannot be replayed cross-origin.

    /v1/* is deliberately unauthenticated: it is the proxy's whole purpose,
    every local client would need the token, and it hands out no secrets.
    """

    def __init__(self, app, token: str, port: int = 1919):
        super().__init__(app)
        self._token = token
        self._origins = {f"http://{host}:{port}" for host in ("localhost", "127.0.0.1", "[::1]")}
        self._hosts = {"localhost", "127.0.0.1", "::1", "[::1]"} | {
            f"{host}:{port}" for host in ("localhost", "127.0.0.1", "[::1]")
        }

    async def dispatch(self, request: Request, call_next):
        path = request.url.path
        if path.startswith(GUARDED_PREFIXES):
            origin = request.headers.get("origin")
            if origin is not None and origin not in self._origins:
                return JSONResponse({"error": "cross-origin request denied"}, status_code=403)
            host = (request.headers.get("host") or "").lower()
            if host and host not in self._hosts:
                return JSONResponse({"error": "invalid host header"}, status_code=403)

            supplied = request.headers.get(TOKEN_HEADER) or request.query_params.get("token") or ""
            # compare_digest, not ==: string comparison returns early on the
            # first differing byte, which leaks the prefix to a timing attack.
            if not secrets.compare_digest(supplied, self._token):
                return JSONResponse(
                    {
                        "error": "control plane requires a token",
                        "hint": f"send it as {TOKEN_HEADER} or ?token=; "
                        f"it lives in {config.control_token_path()}",
                    },
                    status_code=401,
                )
        return await call_next(request)


class _DownstreamDisconnected(Exception):
    """The peer left before inference response headers were available."""


async def _rotation_until_disconnect(request: Request, state: ProxyState, *args, **kwargs):
    """Cancel pending inference and release its claim when a client leaves."""
    operation = asyncio.create_task(_rotation_phase(*args, **kwargs))

    async def watch_disconnect():
        # proxy_handler has already consumed the complete request body. No
        # stream reader competes with this watcher until rotation returns.
        while True:
            message = await request.receive()
            if message["type"] == "http.disconnect":
                return

    watcher = asyncio.create_task(watch_disconnect())
    returned = False
    try:
        done, _pending = await asyncio.wait(
            [operation, watcher], return_when=asyncio.FIRST_COMPLETED
        )
        if watcher in done:
            watcher.result()
            raise _DownstreamDisconnected()
        result = operation.result()
        watcher.cancel()
        await asyncio.gather(watcher, return_exceptions=True)
        returned = True
        return result
    finally:
        if not returned:
            watcher.cancel()
            if not operation.done():
                operation.cancel()
            results = await asyncio.gather(operation, watcher, return_exceptions=True)
            # A 200 may have arrived in the same event-loop turn as disconnect.
            # Rotation transfers that open response and key claim to its caller.
            result = results[0]
            if isinstance(result, tuple) and len(result) == 3:
                response, key, _index = result
                if response is not None:
                    try:
                        await response.aclose()
                    finally:
                        if key:
                            state.end_in_flight(key)


def create_app(state: ProxyState, web_dir: Path | None = None) -> FastAPI:
    limits = httpx.Limits(max_keepalive_connections=100, max_connections=200, keepalive_expiry=30.0)
    proxy_url = config.outbound_proxy()
    client = httpx.AsyncClient(
        http2=config.upstream_http2(),
        proxy=proxy_url if proxy_url else None,
        limits=limits,
        timeout=httpx.Timeout(**config.httpx_timeout_kwargs()),
    )
    router = EndpointRouter(config.upstream_endpoints())
    emb_cache = EmbeddingCache()
    build_catalog = BuildCatalog()
    validations = ValidationStore()
    validation_lock = asyncio.Lock()
    _redis_url = config.redis_url()
    rs = RedisSync(_redis_url) if _redis_url else None
    if rs is not None:
        state.redis_sync = rs

    @asynccontextmanager
    async def lifespan(app: FastAPI):
        async def _pre_warm():
            state.log_cb("⚕ pre-warm: checking all keys...")
            await _health_check_all(state, client, force=True)
            state.log_cb(
                f"⚕ pre-warm done ({len(state.keys)} keys loaded; metadata reachability is not a model test)"
            )

        asyncio.create_task(_pre_warm())
        state.health_task = asyncio.create_task(_background_health_check(state, client))
        state.upstream_task = asyncio.create_task(_background_upstream_probe(state, client))
        if rs is not None:
            rs.on_remote = state.apply_remote_event
            await rs.start()
        yield
        if state.health_task is not None:
            state.health_task.cancel()
        if state.upstream_task is not None:
            state.upstream_task.cancel()
        if rs is not None:
            await rs.close()
        from .compaction import cancel_pending_summaries

        await cancel_pending_summaries(client)
        await client.aclose()

    app = FastAPI(lifespan=lifespan)

    @app.post("/api/validate-model")
    async def validate_model(request: Request) -> JSONResponse:
        try:
            body = await request.json()
        except (ValueError, UnicodeError):
            body = None
        model = body.get("model") if isinstance(body, dict) else None
        if not isinstance(model, str) or "/" not in model or not config.is_valid_model_id(model):
            return JSONResponse(
                {"ok": False, "error": "A valid provider/model ID is required."}, status_code=400
            )
        if validation_lock.locked():
            return JSONResponse(
                {
                    "ok": False,
                    "error": "A tool check is already running. Try again after it finishes.",
                },
                status_code=409,
            )
        from .soak import probe

        async with validation_lock:
            async with httpx.AsyncClient(
                transport=getattr(app.state, "probe_transport", None),
                base_url=f"http://127.0.0.1:{state.port}",
                timeout=60,
                trust_env=False,
            ) as local:
                outcome = await probe(local, model, 60)
            try:
                row = await asyncio.to_thread(validations.record, model, outcome)
            except (OSError, ValueError):
                return JSONResponse(
                    {
                        "ok": False,
                        "error": "Could not save this model check. Check local configuration permissions.",
                    },
                    status_code=503,
                )
        return JSONResponse({"ok": True, "model": model, "validation": row})

    @app.get("/health")
    async def health() -> dict:
        """Process liveness is independent of the optional dashboard bundle."""
        return {"service": "openvidia", "status": "ok", "keys": len(state.keys), "port": state.port}

    @app.get("/ready")
    async def ready() -> JSONResponse:
        live_keys, valid_keys = state.count_live_candidates()
        ready_now = state.running and live_keys > 0 and not state.is_pool_throttled()
        return JSONResponse(
            {
                "service": "openvidia",
                "ready": ready_now,
                "running": state.running,
                "healthy_keys": valid_keys,
                "available_keys": live_keys,
                "upstream": dict(state.upstream),
            },
            status_code=200 if ready_now else 503,
        )

    # Not a wildcard. The dashboard is same-origin with the proxy, so it never
    # needs CORS at all; the only reason to answer any origin is to let a
    # foreign page read the response — which is exactly the thing to prevent
    # when one of the responses is the user's API keys.
    app.add_middleware(
        CORSMiddleware,
        allow_origins=[
            f"http://{host}:{state.port}" for host in ("localhost", "127.0.0.1", "[::1]")
        ],
        allow_methods=["*"],
        allow_headers=["*"],
    )
    app.add_middleware(LocalOnlyMiddleware, token=config.control_token(), port=state.port)
    app.add_middleware(BodyLimitMiddleware)

    if web_dir and web_dir.exists():
        from .webui import attach_webui

        attach_webui(app, state, web_dir)

    # ── Responses API shim → chat/completions (Codex) ──────────────────
    @app.post("/v1/responses")
    async def responses_handler(request: Request):
        if not state.running:
            return JSONResponse({"error": "proxy stopped"}, status_code=503)
        state.stats.requests += 1
        return await handle_responses(request, state, client)

    # ── Anthropic Messages API shim (Claude Code) ───────────────────────
    # Separate endpoint — only active if the user points ANTHROPIC_BASE_URL
    # at localhost:1919. Zero impact on the default Claude Code flow.
    @app.post("/v1/messages")
    async def anthropic_messages_handler(request: Request):
        if not state.running:
            return JSONResponse(
                {
                    "type": "error",
                    "error": {"type": "api_error", "message": "proxy stopped"},
                },
                status_code=503,
            )
        state.stats.requests += 1
        return await handle_anthropic_messages(request, state, client)

    # ── /v1/models in OpenAI format (Codex compatibility) ──────────────
    @app.get("/v1/models")
    async def models_handler():
        if not state.running:
            return JSONResponse({"error": "proxy stopped"}, status_code=503)

        async with state.lock:
            keys = list(state.keys)
        if not keys:
            return JSONResponse({"error": "no keys"}, status_code=503)

        # The alternative endpoints are fallbacks: try them in order until the
        # first one answers with the model list.
        for endpoint in router.healthy_endpoints() or router.endpoints:
            for key in keys:
                if not state.is_key_healthy(key) or not state.key_can_send_rpm(key):
                    continue
                headers = {"Authorization": f"Bearer {key}", "User-Agent": "openvidia/2.0"}
                try:
                    req = client.build_request("GET", endpoint + "models", headers=headers)
                    resp = await client.send(req)
                    if resp.is_success:
                        router.mark_success(endpoint + "models")
                        data = resp.json()
                        await resp.aclose()
                        if isinstance(data.get("data"), list):
                            data["data"], data["catalog"] = await build_catalog.enrich(
                                client, data["data"]
                            )
                            evidence = validations.load()
                            for model in data["data"]:
                                model.pop("validation", None)  # Evidence is local only.
                                if model.get("id") in evidence:
                                    model["validation"] = evidence[model["id"]]
                            # Rebuild the compatibility list from the same
                            # enriched source rather than leave divergent lists.
                            data.pop("models", None)
                        # Keep both keys: "data" (OpenAI standard, used by
                        # Codex) and "models" (used by other clients).
                        if "data" in data and "models" not in data:
                            models = list(data["data"])
                            for m in models:
                                m["slug"] = m.get("id", "")
                                m["display_name"] = m.get("id", "")
                            data["models"] = models
                        # Enrich each model with the health learned from real
                        # traffic (ModelHealth): the dashboard uses it to flag
                        # models with an open circuit or high latency without
                        # needing a second round of API calls.
                        swaps_24h = recent_counts(24)
                        for m in list(data.get("data") or []) + list(data.get("models") or []):
                            mid = m.get("id", "")
                            h = state.model_health.get(mid)
                            if h is not None:
                                m["health"] = h.as_dict()
                            if mid in swaps_24h:
                                m["failovers_24h"] = swaps_24h[mid]
                        # Inject the "openvidia" alias at the top of both lists
                        # so the CLI pickers (Codex, opencode) show it as a
                        # selectable option. The proxy resolves it at runtime to
                        # the model selected in the dashboard.
                        alias = {
                            "id": "openvidia",
                            "object": "model",
                            "slug": "openvidia",
                            "display_name": "OpenVidia (dashboard auto-select)",
                        }
                        if isinstance(data.get("models"), list):
                            data["models"].insert(0, alias)
                        if isinstance(data.get("data"), list):
                            data["data"].insert(0, dict(alias))
                        return JSONResponse(data)
                    await resp.aclose()
                except httpx.HTTPError:
                    continue
        return JSONResponse({"error": "all keys failed"}, status_code=503)

    # ── Internal ops endpoint: not proxied, dashboard-facing ──────────
    # Exposes live per-key health/RPM/in-flight/consecutive-failures so the
    # dashboard can render the whole pool, not just an aggregate count.
    @app.get("/ops/keys")
    async def _ops_keys_inner() -> JSONResponse:
        if not state.running:
            return JSONResponse({"error": "proxy stopped"}, status_code=503)
        async with state.lock:
            out: list[dict] = []
            for idx, key in enumerate(state.keys):
                ks = state._key_states.get(key)
                redacted = key[:5] + "…" + key[-4:] if len(key) > 12 else "***"
                tracker = state.rpm.get(key)
                ku = state.stats.key_usage.get(key)
                out.append(
                    {
                        "index": idx,
                        "key": redacted,
                        "valid": bool(ks and ks.is_valid),
                        "healthy": state.is_key_healthy(key),
                        "cooldown_remaining": round(state.cooldown_remaining(key), 1),
                        "cooldown_reason": state.cooldown_reason(key),
                        "rpm": state.key_rpm(key),
                        "rpm_ceiling": tracker.max_rpm if tracker and tracker.max_rpm else None,
                        "observed_ceiling": tracker.observed_ceiling
                        if tracker and tracker.observed_ceiling
                        else None,
                        "model_score": _key_model_score(state, key),
                        "in_flight": ks.in_flight if ks else 0,
                        "consecutive_failures": ks.consecutive_failures if ks else 0,
                        "requests": ku.requests if ku else 0,
                        "success": ku.success if ku else 0,
                        "failed": ku.failed if ku else 0,
                    }
                )
        return JSONResponse(
            {
                "keys": out,
                "n_keys": len(state.keys),
                "n_healthy": sum(1 for k in state.keys if state.is_key_healthy(k)),
                "n_on_cooldown": sum(1 for k in state.keys if state.is_key_on_cooldown(k)),
                "aggregate_rpm": sum(state.key_rpm(k) for k in state.keys),
                "aggregate_rpm_ceiling": len(state.keys) * 28,
                "aggregate_observed_ceiling": sum(
                    t.observed_ceiling for t in state.rpm.values() if t.observed_ceiling
                ),
                "active_index": state.stats.active_key_index,
            }
        )

    # ── Catch-all proxy → NVIDIA NIM ──────────────────────────────────
    async def provider_response(payload: dict, request: Request):
        """Try explicitly configured providers before committing a response.

        Once any output has reached the client, never retry: a tool call may
        already have caused a side effect. Forward SSE incrementally rather
        than buffering it and labelling it JSON.
        """
        if request.headers.get("X-OpenVidia-Strict-Model") == "1":
            return None
        streaming = bool(payload.get("stream"))
        for provider in load_provider_configs():
            response = await try_fallback(client, payload, provider, stream=streaming)
            if response is None:
                continue
            if streaming:
                try:
                    await _prepare_chat_stream(response)
                except BaseException as exc:
                    await response.aclose()
                    if isinstance(exc, httpx.HTTPError):
                        continue
                    raise
            state.log_cb(f"⇄ fallback → {provider.name}")
            state.stats.success += 1
            headers = {
                "X-OpenVidia-Provider": provider.name,
                "Content-Type": response.headers.get(
                    "content-type", "text/event-stream" if streaming else "application/json"
                ),
            }
            if not streaming:
                try:
                    return Response(content=await response.aread(), headers=headers)
                finally:
                    await response.aclose()

            async def fallback_body(upstream=response):
                try:
                    async for chunk in _response_bytes(upstream):
                        if await request.is_disconnected():
                            break
                        yield chunk
                except httpx.HTTPError:
                    yield _stream_error("fallback stream interrupted")
                finally:
                    await upstream.aclose()

            return StreamingResponse(fallback_body(), headers=headers)
        return None

    @app.api_route(
        "/v1/{full_path:path}",
        methods=["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"],
    )
    async def proxy_handler(full_path: str, request: Request):
        if not state.running:
            return JSONResponse({"error": "proxy stopped"}, status_code=503)

        state.stats.requests += 1

        body = await request.body()
        payload = None
        if body:
            try:
                payload = json.loads(body)
            except json.JSONDecodeError:
                payload = None

        # Model alias: "openvidia" resolves to the user's active model.
        if isinstance(payload, dict):
            req_model = payload.get("model")
            if req_model == "openvidia" or not req_model:
                resolved = default_model(state)
                if not resolved:
                    return JSONResponse(
                        {"error": "no model selected — pick one in the dashboard"},
                        status_code=400,
                    )
                payload["model"] = resolved
                body = json.dumps(payload).encode()

        # Thinking toggle (dashboard setting; never overrides the client).
        if isinstance(payload, dict) and payload.get("model"):
            before = json.dumps(payload, sort_keys=True)
            config.apply_model_options(payload)
            if json.dumps(payload, sort_keys=True) != before:
                body = json.dumps(payload).encode()

        # Auto-compaction: if conversation history exceeds the token budget,
        # summarize older turns transparently so the request stays under limits.
        if (
            isinstance(payload, dict)
            and isinstance(payload.get("messages"), list)
            and full_path.endswith("chat/completions")
        ):
            from .compaction import maybe_compact

            new_messages = await maybe_compact(
                payload["messages"],
                state=state,
                client=client,
                log=state.log_cb,
                model=payload.get("model", "") or "",
            )
            if new_messages is not payload["messages"]:
                payload["messages"] = new_messages
                body = json.dumps(payload).encode()

        # ── Embedding cache (deterministic, RPM-heavy) ────────────────
        # Vectors are deterministic per (model, input): the cache avoids
        # burning the free-tier RPM budget on repeated identical requests
        # (clients recompute them on every restart).
        is_embeddings = (
            isinstance(payload, dict)
            and isinstance(payload.get("input"), (str, list))
            and full_path.endswith("embeddings")
        )
        if is_embeddings:
            cached = emb_cache.get(str(payload.get("model", "")), payload["input"])
            if cached is not None:
                return Response(content=cached, media_type="application/json")

        # ── Key rotation ──────────────────────────────────────────────
        async with state.lock:
            candidates = state.get_candidate_keys(
                payload.get("model", "") if isinstance(payload, dict) else ""
            )

        if not candidates:
            state.log_cb("✗ No valid keys available")
            if isinstance(payload, dict) and full_path.endswith("chat/completions"):
                fallback_response = await provider_response(payload, request)
                if fallback_response is not None:
                    return fallback_response
            return JSONResponse({"error": "no valid keys available"}, status_code=503)

        # ── Circuit breaker: skip model if too many consecutive failures ──────
        # When glm-5.2 or laguna-xs are down on NVIDIA, ALL keys will timeout.
        # Instead of spending 30s×5 attempts = 2.5min on a known-dead model,
        # check the circuit and auto-failover to the next healthy preset.
        requested_model = payload.get("model", "") if isinstance(payload, dict) else ""
        swap: Failover | None = None
        if requested_model and state.is_model_circuit_open(requested_model):
            retry_after = circuit_retry_after(state, requested_model)
            refused = ""
            if not fallback_allowed(
                requested_model, request.headers.get("X-OpenVidia-Strict-Model")
            ):
                state.log_cb(f"🔴 {requested_model} circuit OPEN, fallback=off → 503")
                refused = "fallback disabled"
            else:
                fallback = get_fallback_model(state, requested_model, validations)
                if fallback and isinstance(payload, dict):
                    state.log_cb(f"🔴 {requested_model} circuit OPEN → failover to {fallback}")
                    swap = Failover(requested_model, fallback, "circuit")
                    payload["model"] = fallback
                    config.apply_model_options(payload)
                    body = json.dumps(payload).encode()
                    requested_model = fallback
                    async with state.lock:
                        candidates = state.get_candidate_keys(fallback)
                else:
                    state.log_cb(f"🔴 {requested_model} circuit OPEN, no allowed fallback")
                    refused = "no equal-or-stronger fallback available"
            if refused:
                if full_path.endswith("chat/completions"):
                    fallback_response = await provider_response(payload, request)
                    if fallback_response is not None:
                        return fallback_response
                return JSONResponse(
                    {"error": circuit_message(requested_model, retry_after, refused)},
                    status_code=503,
                    headers={"Retry-After": str(retry_after)},
                )

        nv_path = full_path[3:] if full_path.startswith("v1/") else full_path
        endpoint_urls = router.healthy_endpoints() or router.endpoints

        CLIENT_FWD_HEADERS = {"content-type", "accept", "x-request-id", "x-trace-id"}

        # Saturation gate: weigh live (cooldown-free, RPM-eligible) candidates
        # against the FULL pool size, not just len(candidates). The proxy's
        # get_candidate_keys() drops invalid keys and sorts cooldown ones to the
        # tail, so len(candidates) can be small even when the pool is healthy.
        # Using the full pool as the denominator makes the gate fire correctly
        # when most of the 25 keys are on cooldown (the historical Codex block).
        _live, _total_pool = _live_pool_snapshot(state, candidates)
        _pool_saturated = _total_pool > 0 and _live < max(1, int(_total_pool * _MIN_LIVE_FRACTION))
        last_status = 429 if _pool_saturated else 503
        if _pool_saturated:
            state.log_cb(
                f"⚠ pool saturated ({_live}/{_total_pool} live) → skip rotation, try model fallback"
            )

        # Bounded rotation via shared _rotation_phase (same logic as shims).
        # The catch-all passes method + raw content so it supports GET, POST,
        # PUT, etc. — the shims use the default POST + json=payload.
        _payload_for_rotation = payload if isinstance(payload, dict) else {"model": ""}
        _outcome: dict = {}

        def _hdr(k, idx):
            h = {
                "Authorization": f"Bearer {k}",
                "User-Agent": "openvidia/2.0",
            }
            for hk, hv in request.headers.items():
                if hk.lower() in CLIENT_FWD_HEADERS:
                    h[hk] = hv
            if "content-type" not in {hk.lower() for hk in h}:
                h["Content-Type"] = "application/json"
            return h

        # Multi-endpoint failover: try the first healthy endpoint. Host errors
        # temporarily blacklist it; a 504 is model latency, not proof that the
        # shared host or its catalog is down. A deterministic
        # error (400/401/404) will not turn out differently on another host:
        # stop right away. An "exhausted" (budget spent) is NOT the host being
        # down: try the next one without blacklisting.
        async def rotate(url: str):
            return await _rotation_until_disconnect(
                request,
                state,
                client,
                url,
                _payload_for_rotation,
                _hdr,
                state,
                candidates,
                max_attempts=_MAX_ROTATE_ATTEMPTS,
                timeout=_ROTATE_SEND_TIMEOUT,
                stream=not is_embeddings,
                log_tag="catch-all",
                outcome_box=_outcome,
                method=request.method,
                content=body if body else None,
                probe_timeout=_MODEL_PROBE_TIMEOUT,
                prepare_response=(
                    _prepare_chat_stream
                    if full_path.endswith("chat/completions")
                    and isinstance(payload, dict)
                    and payload.get("stream")
                    else None
                ),
            )

        resp = None
        used_key = ""
        used_idx = -1
        for endpoint in endpoint_urls:
            url = endpoint + nv_path
            try:
                resp, used_key, used_idx = await rotate(url)
                if _outcome.get("queue_timeout") and full_path.endswith("chat/completions"):
                    queued_model = _payload_for_rotation.get("model", "")
                    fallback = None
                    if fallback_allowed(
                        queued_model, request.headers.get("X-OpenVidia-Strict-Model")
                    ):
                        fallback = get_fallback_model(state, queued_model, validations)
                    if fallback:
                        async with state.lock:
                            candidates = state.get_candidate_keys(fallback)
                        if candidates:
                            state.log_cb(f"⇄ {queued_model} queue deadline → {fallback}")
                            swap = Failover(queued_model, fallback, "queue")
                            _payload_for_rotation["model"] = fallback
                            config.apply_model_options(_payload_for_rotation)
                            body = json.dumps(_payload_for_rotation).encode()
                            _outcome.clear()
                            resp, used_key, used_idx = await rotate(url)
                    if resp is not None and resp.status_code == 200:
                        router.mark_success(url)
                    break
            except _DownstreamDisconnected:
                return Response(status_code=499)
            if resp is not None and resp.status_code == 200:
                router.mark_success(url)
                break
            endpoint_status = (
                resp.status_code if resp is not None else (_outcome.get("status") or 0)
            )
            _endpoint_dead = endpoint_status >= 500 and endpoint_status != 504
            if _endpoint_dead and not (_outcome.get("exhausted") or _outcome.get("queue_timeout")):
                router.mark_failure(url)
            if _outcome.get("deterministic") or _outcome.get("queue_timeout"):
                break
            resp = None

        if resp is not None and resp.status_code == 200:
            # CORS is the middleware's job. Setting the headers by hand here
            # re-introduced the wildcard the middleware no longer sends, on the
            # one route that carries model output.
            out_headers = {
                k: v for k, v in resp.headers.items() if k.lower() not in STRIPPED_RESPONSE_HEADERS
            }
            _sent_model = _payload_for_rotation.get("model", "")
            if full_path.endswith("chat/completions"):
                out_headers.update(served_headers(_sent_model, swap))
                if swap:
                    record_failover(swap)
            chat_ttft = resp.extensions.get("openvidia.chat_ttft")
            if chat_ttft is None:
                state.stats.success += 1
                state.stats.record_key_usage(used_key, ok=True)

            if is_embeddings:
                emb_body = await resp.aread()
                await resp.aclose()
                state.end_in_flight(used_key)
                if _sent_model:
                    emb_cache.set(_sent_model, payload["input"], emb_body)
                return Response(content=emb_body, media_type="application/json")

            async def body_iter(resp=resp, key=used_key, orig_idx=used_idx):
                try:
                    # aiter_bytes, not aiter_raw: httpx asks for gzip by
                    # default, and content-encoding is stripped from the
                    # forwarded headers above. Passing the raw stream through
                    # would hand the client compressed bytes labelled identity.
                    async for chunk in _response_bytes(resp):
                        if await request.is_disconnected():
                            break
                        yield chunk
                    else:
                        if chat_ttft is not None:
                            state.stats.success += 1
                            state.stats.record_key_usage(key, ok=True)
                            state.record_model_result(_sent_model, ok=True, ttft=chat_ttft)
                            state.record_key_model_result(key, _sent_model, ok=True, ttft=chat_ttft)
                except httpx.HTTPError as exc:
                    # The client already has a 200 and some bytes, so there is
                    # no status left to change. Say so in the stream instead of
                    # closing cleanly, which reads as a complete answer.
                    state.record_model_result(_sent_model, status=502)
                    if key and _sent_model:
                        state.record_key_model_result(key, _sent_model, ok=False)
                    state.stats.record_key_usage(key, ok=False, error="upstream stream interrupted")
                    state.log_cb(f"key[{orig_idx}] stream interrupted ({type(exc).__name__})")
                    yield _stream_error("upstream stream interrupted")
                finally:
                    state.end_in_flight(key)
                    await resp.aclose()

            return StreamingResponse(body_iter(), status_code=resp.status_code, headers=out_headers)

        # Rotation failed. _rotation_phase already closed the response and
        # captured the upstream status and body in _outcome.
        if _outcome.get("status"):
            last_status = _outcome["status"]

        model_name = payload.get("model", "") if isinstance(payload, dict) else ""
        # Same exemption the rotation loop applies: a saturated upstream worker
        # pool says nothing about this model, and scoring it here would reopen
        # the circuit the loop just declined to open.
        if model_name and not (_outcome.get("exhausted") or _outcome.get("queue_timeout")):
            state.record_model_result(model_name, status=last_status)
            if used_key:
                state.record_key_model_result(used_key, model_name, ok=False)

        # A request the provider rejected outright keeps its own status: a 400
        # reported as 503 tells the client to retry something that cannot work.
        if _outcome.get("deterministic"):
            return JSONResponse(
                {
                    "error": _upstream_error_message(_outcome),
                    "last_upstream_status": last_status,
                },
                status_code=last_status or 400,
            )

        if isinstance(payload, dict) and full_path.endswith("chat/completions"):
            fallback_response = await provider_response(payload, request)
            if fallback_response is not None:
                return fallback_response

        if _outcome.get("queue_timeout"):
            return JSONResponse(
                {"error": queue_message(model_name), "last_upstream_status": 503},
                status_code=503,
                headers={"Retry-After": str(QUEUE_RETRY_AFTER_S)},
            )

        if state.is_pool_throttled():
            retry_in = int(state.pool_throttle_remaining()) + 1
            return JSONResponse(
                {
                    "error": (
                        "upstream rate limit applies to the whole account, not to individual "
                        "keys — rotating cannot help. Retry shortly."
                    ),
                    "last_upstream_status": 429,
                },
                status_code=429,
                headers={"Retry-After": str(retry_in)},
            )

        msg = "all keys exhausted"
        if model_name:
            msg += f" for {model_name}"
        if model_name and state.is_model_circuit_open(model_name):
            msg += " (circuit open — will auto-failover on next request)"
        return JSONResponse(
            {
                "error": _upstream_error_message(_outcome, msg),
                "last_upstream_status": last_status,
            },
            status_code=last_status,
        )

    # ── /ops/health — live model & pool health dashboard ──────────────
    @app.get("/ops/health")
    async def _ops_health() -> JSONResponse:
        """Structured health report: model circuit states, pool stats, recent logs."""
        now = time.time()
        models_out = []
        for model, h in state.model_health.items():
            models_out.append(
                {
                    "model": model,
                    "requests": h.requests,
                    "success": h.success,
                    "failure_rate": round(h.failure_rate, 2),
                    "too_slow": h.too_slow,
                    "gateway_timeouts": h.gateway_timeouts,
                    "rate_limited": h.rate_limited,
                    "median_ttft_s": round(h.median_ttft, 1),
                    "circuit_open": h.is_circuit_open,
                    "consecutive_failures": h.consecutive_failures,
                    "circuit_reset_in_s": max(
                        0, round(h.CIRCUIT_RESET_AFTER - (now - h.circuit_opened_at), 1)
                    )
                    if h.is_circuit_open
                    else 0,
                }
            )
        live_keys, valid_keys = state.count_live_candidates()
        recent_logs = list(state.log_buffer)[-50:]
        return JSONResponse(
            {
                "pool": {
                    "n_keys": len(state.keys),
                    "n_healthy": valid_keys,
                    "n_live_rpm": live_keys,
                    "n_on_cooldown": sum(1 for k in state.keys if state.is_key_on_cooldown(k)),
                    "aggregate_rpm": sum(state.key_rpm(k) for k in state.keys),
                    "rpm_ceiling": len(state.keys) * 28,
                    "aggregate_observed_ceiling": sum(
                        t.observed_ceiling for t in state.rpm.values() if t.observed_ceiling
                    ),
                },
                "endpoints": router.as_dict(),
                "embedding_cache": emb_cache.as_dict(),
                "redis": bool(rs.enabled) if rs is not None else False,
                "models": models_out,
                "presets": config.load_saved_presets(),
                "active_model": state.active_model,
                "total_requests": state.stats.requests,
                "total_success": state.stats.success,
                "total_rotations": state.stats.rotations,
                "recent_logs": recent_logs,
            }
        )

    return app
