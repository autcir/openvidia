"""Failover must never move a request to a weaker model, and must say when it moves one."""

from __future__ import annotations

import json
import time
from contextlib import asynccontextmanager

import httpx
import pytest

from openvidia import config, failover, proxy_app
from openvidia.proxy_state import ModelHealth, ProxyState, ProxyStats
from openvidia.upstream_router import EndpointRouter

ENDPOINT = "https://configured.example/v1/"
KIMI = "moonshotai/kimi-k3.1-pro"
GLM_FLASH = "z-ai/glm-5.3-flash"
INKLING = "thinkingmachines/inkling-2-small"
ULTRA = "nvidia/nemotron-3-ultra-550b-a55b"
QUEUE_BODY = b'{"error":"queue max_wait_ms limit reached"}'
CHAT_OK = {"choices": [{"message": {"content": "OK"}}]}


def set_options(**changes):
    opts = config.model_options()
    opts.update(changes)
    config.save_model_options(opts)


def set_per_model(model, **entry):
    opts = config.model_options()
    per = dict(opts.get("per_model") or {})
    per[model] = {**per.get(model, {}), **entry}
    opts["per_model"] = per
    config.save_model_options(opts)


def open_circuit(state, model):
    health = ModelHealth()
    health.consecutive_failures = health.CIRCUIT_OPEN_AFTER
    health.circuit_opened_at = time.time()
    state.model_health[model] = health


def log_rows():
    path = failover.log_path()
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


@asynccontextmanager
async def proxy(monkeypatch, handler):
    class NoBuildMetadata:
        async def enrich(self, client, models):
            return models, {}

    router = EndpointRouter([ENDPOINT])
    state = ProxyState(["nvapi-test"], ProxyStats(), lambda _line: None)
    upstream = httpx.AsyncClient(transport=httpx.MockTransport(handler))
    actual_client = httpx.AsyncClient
    with monkeypatch.context() as patch:
        patch.setattr(proxy_app.httpx, "AsyncClient", lambda **_kwargs: upstream)
        patch.setattr(proxy_app, "EndpointRouter", lambda _endpoints: router)
        patch.setattr(proxy_app, "BuildCatalog", NoBuildMetadata)
        patch.setattr(config, "upstream_endpoints", lambda: [ENDPOINT])
        app = proxy_app.create_app(state)
    try:
        async with actual_client(
            transport=httpx.ASGITransport(app=app), base_url="http://localhost:1919"
        ) as client:
            yield client, state
    finally:
        await upstream.aclose()


def chat(model, **extra):
    return {"model": model, "messages": [{"role": "user", "content": "hi"}], **extra}


def queue_for_kimi(seen):
    def respond(request):
        model = json.loads(request.content)["model"]
        seen.append(model)
        if model == KIMI:
            return httpx.Response(503, content=QUEUE_BODY)
        return httpx.Response(200, json={**CHAT_OK, "model": model})

    return respond


# ── Classes ────────────────────────────────────────────────────────────


@pytest.mark.parametrize(
    ("model", "expected"),
    [
        (KIMI, "frontier"),
        (ULTRA, "frontier"),
        (GLM_FLASH, "fast"),
        (INKLING, "small"),
        ("meta/llama-3.1-8b-instruct", "small"),
        ("vendor/unheard-of", None),
    ],
)
def test_builtin_classes(model, expected):
    assert failover.model_class(model) == expected


def test_a_configured_class_beats_the_builtin_table():
    set_options(model_classes={"vendor/unheard-of": "strong", GLM_FLASH: "frontier"})
    assert failover.model_class("vendor/unheard-of") == "strong"
    assert failover.model_class(GLM_FLASH) == "frontier"


def test_an_invalid_configured_class_is_ignored():
    set_options(model_classes={INKLING: "godlike"})
    assert failover.model_class(INKLING) == "small"


# ── Choosing a target ──────────────────────────────────────────────────


class Validations:
    def __init__(self, passed):
        self.passed = passed

    def load(self):
        return {m: {"status": "passed"} for m in self.passed}


def make_state():
    return ProxyState(["k"], ProxyStats(), lambda _msg: None)


def test_a_weaker_model_is_never_chosen(monkeypatch):
    set_per_model(KIMI, fallback_to=None)
    monkeypatch.setattr(config, "load_saved_presets", lambda: [INKLING, GLM_FLASH])
    chosen = failover.get_fallback_model(make_state(), "z-ai/glm-5.2", Validations([INKLING]))
    assert chosen is None


def test_the_same_class_is_chosen(monkeypatch):
    monkeypatch.setattr(config, "load_saved_presets", lambda: [INKLING, ULTRA])
    chosen = failover.get_fallback_model(make_state(), "z-ai/glm-5.2", Validations([]))
    assert chosen == ULTRA


def test_a_stronger_model_may_replace_a_weaker_one(monkeypatch):
    monkeypatch.setattr(config, "load_saved_presets", lambda: [ULTRA])
    assert failover.get_fallback_model(make_state(), GLM_FLASH, Validations([])) == ULTRA


def test_a_model_of_unknown_class_gets_no_implicit_fallback(monkeypatch):
    monkeypatch.setattr(config, "load_saved_presets", lambda: [ULTRA])
    assert failover.get_fallback_model(make_state(), "vendor/unheard-of", Validations([])) is None


def test_an_unknown_candidate_is_skipped(monkeypatch):
    monkeypatch.setattr(config, "load_saved_presets", lambda: ["vendor/unheard-of", ULTRA])
    assert failover.get_fallback_model(make_state(), "z-ai/glm-5.2", Validations([])) == ULTRA


def test_fallback_to_is_the_only_source_and_keeps_its_order(monkeypatch):
    monkeypatch.setattr(config, "load_saved_presets", lambda: [ULTRA])
    set_per_model(KIMI, fallback_to=[INKLING, GLM_FLASH])
    state = make_state()
    assert failover.get_fallback_model(state, KIMI, Validations([ULTRA])) == INKLING
    open_circuit(state, INKLING)
    assert failover.get_fallback_model(state, KIMI, Validations([ULTRA])) == GLM_FLASH
    open_circuit(state, GLM_FLASH)
    assert failover.get_fallback_model(state, KIMI, Validations([ULTRA])) is None


def test_kimi_defaults_to_glm_flash_then_nothing(monkeypatch):
    monkeypatch.setattr(config, "load_saved_presets", lambda: [ULTRA])
    state = make_state()
    assert failover.get_fallback_model(state, KIMI, Validations([ULTRA])) == GLM_FLASH
    open_circuit(state, GLM_FLASH)
    assert failover.get_fallback_model(state, KIMI, Validations([ULTRA])) is None


def test_an_empty_fallback_to_means_never_swap(monkeypatch):
    monkeypatch.setattr(config, "load_saved_presets", lambda: [ULTRA])
    set_per_model(KIMI, fallback_to=[])
    assert failover.get_fallback_model(make_state(), KIMI, Validations([ULTRA])) is None


# ── Chat completions ───────────────────────────────────────────────────


@pytest.mark.asyncio
async def test_queue_deadline_fails_over_to_the_explicit_target_and_says_so(monkeypatch):
    set_options(fallback="auto")
    seen = []
    async with proxy(monkeypatch, queue_for_kimi(seen)) as (client, _state):
        response = await client.post("/v1/chat/completions", json=chat(KIMI))
    assert response.status_code == 200
    assert seen == [KIMI, GLM_FLASH]
    assert response.json()["model"] == GLM_FLASH
    assert response.headers["X-OpenVidia-Served-Model"] == GLM_FLASH
    assert response.headers["X-OpenVidia-Failover"] == f"{KIMI} -> {GLM_FLASH}; motivo=queue"
    rows = log_rows()
    assert len(rows) == 1
    assert (rows[0]["requested"], rows[0]["served"], rows[0]["reason"]) == (
        KIMI,
        GLM_FLASH,
        "queue",
    )
    assert rows[0]["ts"]


@pytest.mark.asyncio
async def test_streamed_chunks_carry_the_model_that_answered(monkeypatch):
    set_options(fallback="auto")

    def respond(request):
        model = json.loads(request.content)["model"]
        if model == KIMI:
            return httpx.Response(503, content=QUEUE_BODY)
        chunk = {"model": model, "choices": [{"index": 0, "delta": {"content": "hi"}}]}
        body = f"data: {json.dumps(chunk)}\n\ndata: [DONE]\n\n".encode()
        return httpx.Response(200, content=body, headers={"content-type": "text/event-stream"})

    async with proxy(monkeypatch, respond) as (client, _state):
        response = await client.post("/v1/chat/completions", json=chat(KIMI, stream=True))
    assert response.status_code == 200
    assert f'"model": "{GLM_FLASH}"' in response.text
    assert response.headers["X-OpenVidia-Failover"].endswith("motivo=queue")


@pytest.mark.asyncio
async def test_queue_deadline_without_an_allowed_target_is_a_503_with_retry_after(monkeypatch):
    set_options(fallback="auto")
    set_per_model(KIMI, fallback_to=[])
    seen = []
    async with proxy(monkeypatch, queue_for_kimi(seen)) as (client, _state):
        response = await client.post("/v1/chat/completions", json=chat(KIMI))
    assert response.status_code == 503
    assert seen == [KIMI]
    assert int(response.headers["Retry-After"]) > 0
    assert "queued on NVIDIA" in response.json()["error"]
    assert KIMI in response.json()["error"]
    assert log_rows() == []


@pytest.mark.asyncio
async def test_queue_deadline_with_fallback_off_is_a_503_with_retry_after(monkeypatch):
    seen = []
    async with proxy(monkeypatch, queue_for_kimi(seen)) as (client, _state):
        response = await client.post("/v1/chat/completions", json=chat(KIMI))
    assert response.status_code == 503
    assert seen == [KIMI]
    assert int(response.headers["Retry-After"]) > 0


@pytest.mark.asyncio
async def test_queue_deadline_never_falls_to_a_weaker_preset(monkeypatch):
    set_options(fallback="auto")
    set_per_model("z-ai/glm-5.2", fallback=None)
    monkeypatch.setattr(config, "load_saved_presets", lambda: [INKLING])
    seen = []

    def respond(request):
        model = json.loads(request.content)["model"]
        seen.append(model)
        if model == "z-ai/glm-5.2":
            return httpx.Response(503, content=QUEUE_BODY)
        return httpx.Response(200, json=CHAT_OK)

    async with proxy(monkeypatch, respond) as (client, _state):
        response = await client.post("/v1/chat/completions", json=chat("z-ai/glm-5.2"))
    assert response.status_code == 503
    assert seen == ["z-ai/glm-5.2"]
    assert "Retry-After" in response.headers


@pytest.mark.asyncio
async def test_open_circuit_fails_over_and_says_so(monkeypatch):
    set_options(fallback="auto")
    seen = []

    def respond(request):
        seen.append(json.loads(request.content)["model"])
        return httpx.Response(200, json=CHAT_OK)

    async with proxy(monkeypatch, respond) as (client, state):
        open_circuit(state, KIMI)
        response = await client.post("/v1/chat/completions", json=chat(KIMI))
    assert response.status_code == 200
    assert seen == [GLM_FLASH]
    assert response.headers["X-OpenVidia-Failover"] == f"{KIMI} -> {GLM_FLASH}; motivo=circuit"
    assert log_rows()[0]["reason"] == "circuit"


@pytest.mark.asyncio
async def test_open_circuit_without_an_allowed_target_is_a_503_with_retry_after(monkeypatch):
    set_options(fallback="auto")
    seen = []

    def respond(request):
        seen.append(json.loads(request.content)["model"])
        return httpx.Response(200, json=CHAT_OK)

    async with proxy(monkeypatch, respond) as (client, state):
        open_circuit(state, KIMI)
        open_circuit(state, GLM_FLASH)
        response = await client.post("/v1/chat/completions", json=chat(KIMI))
    assert response.status_code == 503
    assert seen == []
    assert 1 <= int(response.headers["Retry-After"]) <= 121
    assert "retry in" in response.json()["error"]


@pytest.mark.asyncio
async def test_a_plain_request_reports_the_serving_model_without_a_failover_header(monkeypatch):
    async with proxy(monkeypatch, lambda _r: httpx.Response(200, json=CHAT_OK)) as (client, _s):
        response = await client.post("/v1/chat/completions", json=chat(KIMI))
    assert response.headers["X-OpenVidia-Served-Model"] == KIMI
    assert "X-OpenVidia-Failover" not in response.headers
    assert log_rows() == []


@pytest.mark.asyncio
@pytest.mark.parametrize("circuit", [False, True])
async def test_strict_model_header_still_blocks_every_swap(monkeypatch, circuit):
    set_options(fallback="on")
    seen = []
    async with proxy(monkeypatch, queue_for_kimi(seen)) as (client, state):
        if circuit:
            open_circuit(state, KIMI)
        response = await client.post(
            "/v1/chat/completions", json=chat(KIMI), headers={"X-OpenVidia-Strict-Model": "1"}
        )
    assert response.status_code == 503
    assert GLM_FLASH not in seen
    assert "X-OpenVidia-Failover" not in response.headers
    assert log_rows() == []


@pytest.mark.asyncio
async def test_the_models_list_carries_the_failover_count(monkeypatch):
    set_options(fallback="auto")

    def respond(request):
        if request.url.path.endswith("/models"):
            return httpx.Response(200, json={"data": [{"id": KIMI}, {"id": GLM_FLASH}]})
        return queue_for_kimi([])(request)

    async with proxy(monkeypatch, respond) as (client, _state):
        await client.post("/v1/chat/completions", json=chat(KIMI))
        catalog = await client.get("/v1/models")
    by_id = {m["id"]: m for m in catalog.json()["data"]}
    assert by_id[KIMI]["failovers_24h"] == 1
    assert "failovers_24h" not in by_id[GLM_FLASH]


# ── Log ────────────────────────────────────────────────────────────────


def test_recent_counts_ignores_old_and_broken_lines():
    path = failover.log_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    old = "2020-01-01T00:00:00+00:00"
    fresh = failover.datetime.now(failover.UTC).isoformat(timespec="seconds")
    lines = [
        json.dumps({"ts": old, "requested": KIMI, "served": GLM_FLASH, "reason": "queue"}),
        json.dumps({"ts": fresh, "requested": KIMI, "served": GLM_FLASH, "reason": "queue"}),
        "not json",
        json.dumps({"requested": KIMI}),
    ]
    path.write_text("\n".join(lines) + "\n")
    assert failover.recent_counts(24) == {KIMI: 1}


def test_a_log_failure_never_raises(monkeypatch, tmp_path):
    blocker = tmp_path / "file"
    blocker.write_text("x")
    monkeypatch.setattr(config, "data_dir", lambda: blocker / "inner")
    failover.record_failover(failover.Failover(KIMI, GLM_FLASH, "queue"))


# ── Responses (Codex) ──────────────────────────────────────────────────


def sse_ok(model):
    chunk = {"model": model, "choices": [{"index": 0, "delta": {"content": "hi"}}]}
    return f"data: {json.dumps(chunk)}\n\ndata: [DONE]\n\n".encode()


@pytest.mark.asyncio
async def test_responses_circuit_failover_names_the_served_model(monkeypatch):
    set_options(fallback="auto")
    seen = []

    def respond(request):
        seen.append(json.loads(request.content)["model"])
        return httpx.Response(200, json={**CHAT_OK, "model": seen[-1]})

    async with proxy(monkeypatch, respond) as (client, state):
        state.active_model = KIMI
        open_circuit(state, KIMI)
        response = await client.post("/v1/responses", json={"input": "hi"})
    assert response.status_code == 200
    assert seen == [GLM_FLASH]
    assert response.json()["model"] == GLM_FLASH
    assert response.headers["X-OpenVidia-Failover"] == f"{KIMI} -> {GLM_FLASH}; motivo=circuit"


@pytest.mark.asyncio
async def test_responses_circuit_without_a_target_is_a_503_with_retry_after(monkeypatch):
    set_options(fallback="auto")
    async with proxy(monkeypatch, lambda _r: httpx.Response(200, json=CHAT_OK)) as (client, state):
        state.active_model = KIMI
        open_circuit(state, KIMI)
        open_circuit(state, GLM_FLASH)
        response = await client.post("/v1/responses", json={"input": "hi"})
    assert response.status_code == 503
    assert int(response.headers["Retry-After"]) > 0


@pytest.mark.asyncio
async def test_responses_stream_queue_failover_reports_the_served_model(monkeypatch):
    set_options(fallback="auto")

    def respond(request):
        model = json.loads(request.content)["model"]
        if model == KIMI:
            return httpx.Response(503, content=QUEUE_BODY)
        return httpx.Response(
            200, content=sse_ok(model), headers={"content-type": "text/event-stream"}
        )

    async with proxy(monkeypatch, respond) as (client, state):
        state.active_model = KIMI
        response = await client.post("/v1/responses", json={"input": "hi", "stream": True})
    events = [
        json.loads(line[6:])
        for line in response.text.splitlines()
        if line.startswith("data: ") and line != "data: [DONE]"
    ]
    completed = [e for e in events if e.get("type") == "response.completed"]
    assert completed and completed[0]["response"]["model"] == GLM_FLASH
    rows = log_rows()
    assert (rows[0]["requested"], rows[0]["served"], rows[0]["reason"]) == (
        KIMI,
        GLM_FLASH,
        "queue",
    )
    assert all("failover" not in json.dumps(e).lower() for e in events)


@pytest.mark.asyncio
async def test_responses_stream_never_falls_to_a_weaker_model(monkeypatch):
    set_options(fallback="auto")
    set_per_model(KIMI, fallback_to=[])
    monkeypatch.setattr(config, "load_saved_presets", lambda: [INKLING])
    seen = []

    def respond(request):
        model = json.loads(request.content)["model"]
        seen.append(model)
        return httpx.Response(503, content=QUEUE_BODY)

    async with proxy(monkeypatch, respond) as (client, state):
        state.active_model = KIMI
        response = await client.post("/v1/responses", json={"input": "hi", "stream": True})
    assert set(seen) == {KIMI}
    assert "response.failed" in response.text
    assert "queued on NVIDIA" in response.text
    assert log_rows() == []


@pytest.mark.asyncio
async def test_responses_non_stream_queue_failure_has_retry_after(monkeypatch):
    async with proxy(monkeypatch, lambda _r: httpx.Response(503, content=QUEUE_BODY)) as (c, s):
        s.active_model = KIMI
        response = await c.post("/v1/responses", json={"input": "hi"})
    assert response.status_code == 503
    assert int(response.headers["Retry-After"]) > 0


# ── Messages (Claude Code) ─────────────────────────────────────────────


@pytest.mark.asyncio
async def test_messages_queue_failure_has_retry_after_and_no_swap(monkeypatch):
    set_options(fallback="on")
    seen = []

    def respond(request):
        seen.append(json.loads(request.content)["model"])
        return httpx.Response(503, content=QUEUE_BODY)

    async with proxy(monkeypatch, respond) as (client, state):
        state.active_model = KIMI
        response = await client.post(
            "/v1/messages",
            json={"model": KIMI, "max_tokens": 16, "messages": [{"role": "user", "content": "hi"}]},
        )
    assert response.status_code == 503
    assert set(seen) == {KIMI}
    assert int(response.headers["Retry-After"]) > 0
