#!/usr/bin/env python3
"""Over-the-wire differential harness comparing two proxy binaries.

Compares real HTTP behavior between a reference binary (Go) and a target
binary (Rust, or Go for self-test) by running identical scenarios against
fresh scripted mock upstreams and comparing:
  - client-observed HTTP status, content-type, JSON/SSE body payloads
  - what the upstream actually received (paths, auth, rewritten model/body)

Self-test mode (--self-test) runs:
  - negative control: reference vs reference with identical configs -> expects 0 diffs
  - positive control: reference vs reference with deliberately altered config -> expects >0 diffs

Usage:
  python tools/differential/diff_harness.py --reference /path/to/ref-proxy --target /path/to/new-proxy
  python tools/differential/diff_harness.py --self-test --reference /path/to/ref-proxy --report out.json

WARNING — HISTORICAL GO DIFFERENTIAL TOOL, NOT A RED-LINE SPECIFICATION:
This harness compares against the legacy Go binary (`v2026.12.22.1`). The Go reference predates the project's
downstream-invisibility red line fixes and exhibits known forbidden behaviors (e.g. non-streaming retry SSE
keepalive / HTTP 200 `text/event-stream` errors, hardcoded `overloaded_error`, `p429-ant-*` envelope prefixes,
unconditional fast_route headers, `reasoning` pin echo, `response.completed` on incomplete). Any diff produced
by this harness that matches a red-line fix in `CLAUDE.md` section 1 / `docs/DESIGN.md` is EXPECTED and CORRECT
in current Rust. NEVER use diffs from this tool to revert red-line fixes in Rust code, tests, or goldens.

How pass/fail works now:
- `--target` responses are ALWAYS checked for red-line invariants (no HTTP 200 SSE to non-stream model
  clients, real live non-zero `created_at`/`created` Unix timestamps within +/-600s checked BEFORE
  volatile-key normalization drops them, no `p429-ant-*` envelope prefixes or `p429`/`proxy429` brand IDs,
  `status:"incomplete"` uses `response.incomplete`, `response.failed` `error.code` uses OpenAI vocabulary).
- Exit code 0 in normal mode requires `target_redline_violations` to be empty AND (`total_diffs == 0` or
  `--allow-legacy-diff` is explicitly passed). `--allow-legacy-diff` is the mode for inspecting diffs against
  pre-red-line Go `v2026.12.22.1`: expected red-line diffs vs Go are allowed, target red-line violations are not.
"""
import argparse
import http.client
import json
import os
import pathlib
import socket
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ROOT = pathlib.Path(__file__).resolve().parents[2]

ANTH_JSON = {
    "id": "msg_01",
    "type": "message",
    "role": "assistant",
    "model": "upstream-model",
    "content": [{"type": "text", "text": "hello from upstream"}],
    "stop_reason": "end_turn",
    "usage": {"input_tokens": 12, "output_tokens": 4},
}


def sse_block(event, data):
    payload = json.dumps(data, ensure_ascii=False, separators=(",", ":")) if not isinstance(data, str) else data
    return f"event: {event}\ndata: {payload}\n\n".encode("utf-8")


SSE_TEXT = b"".join([
    sse_block("message_start", {"type": "message_start", "message": {"id": "msg_s1", "type": "message", "role": "assistant", "model": "upstream-model", "content": [], "usage": {"input_tokens": 10, "output_tokens": 1, "cache_read_input_tokens": 5}}}),
    sse_block("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
    sse_block("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Hello "}}),
    sse_block("content_block_delta", {"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "wrong-index"}}),
])
# Use clean index-consistent SSE for the real scenario:
SSE_TEXT = b"".join([
    sse_block("message_start", {"type": "message_start", "message": {"id": "msg_s1", "type": "message", "role": "assistant", "model": "upstream-model", "content": [], "usage": {"input_tokens": 10, "output_tokens": 1, "cache_read_input_tokens": 5}}}),
    sse_block("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
    sse_block("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Hello "}}),
    sse_block("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "world"}}),
    sse_block("content_block_stop", {"type": "content_block_stop", "index": 0}),
    sse_block("message_delta", {"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 5}}),
    sse_block("message_stop", {"type": "message_stop"}),
])

SSE_THINKING = b"".join([
    sse_block("message_start", {"type": "message_start", "message": {"id": "msg_t1", "type": "message", "role": "assistant", "model": "upstream-model", "content": [], "usage": {"input_tokens": 8, "output_tokens": 1}}}),
    sse_block("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
    sse_block("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "ponder"}}),
    sse_block("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "sig-1"}}),
    sse_block("content_block_stop", {"type": "content_block_stop", "index": 0}),
    sse_block("content_block_start", {"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}}),
    sse_block("content_block_delta", {"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "final"}}),
    sse_block("content_block_stop", {"type": "content_block_stop", "index": 1}),
    sse_block("message_delta", {"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 9}}),
    sse_block("message_stop", {"type": "message_stop"}),
])

SSE_TOOL = b"".join([
    sse_block("message_start", {"type": "message_start", "message": {"id": "msg_tool1", "type": "message", "role": "assistant", "model": "upstream-model", "content": [], "usage": {"input_tokens": 15, "output_tokens": 1}}}),
    sse_block("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {}}}),
    sse_block("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": '{"city":"'}}),
    sse_block("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": 'BJ"}'}}),
    sse_block("content_block_stop", {"type": "content_block_stop", "index": 0}),
    sse_block("message_delta", {"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 11}}),
    sse_block("message_stop", {"type": "message_stop"}),
])

SSE_INSTREAM_429 = sse_block("error", {"type": "error", "error": {"type": "rate_limit_error", "message": "rate limited inside 200"}})


class MockState:
    def __init__(self, mode):
        self.mode = mode
        self.lock = threading.Lock()
        self.requests = []
        self.calls = 0

    def next_response(self, method, path, headers, body):
        with self.lock:
            self.calls += 1
            n = self.calls
            self.requests.append({
                "method": method,
                "path": path,
                "authorization": headers.get("Authorization", ""),
                "x_api_key": headers.get("X-Api-Key", ""),
                "body_json": parse_json_or_none(body),
            })
        m = self.mode
        if m == "ok_json":
            return 200, {"Content-Type": "application/json"}, json_bytes(ANTH_JSON)
        if m == "sse_text":
            return 200, {"Content-Type": "text/event-stream"}, SSE_TEXT
        if m == "sse_thinking":
            return 200, {"Content-Type": "text/event-stream"}, SSE_THINKING
        if m == "sse_tool":
            return 200, {"Content-Type": "text/event-stream"}, SSE_TOOL
        if m == "flaky_429_then_ok":
            if n <= 2:
                return 429, {"Content-Type": "application/json", "Retry-After": "0"}, json_bytes({"error": {"type": "rate_limit_error", "message": "429 mock"}})
            return 200, {"Content-Type": "application/json"}, json_bytes(ANTH_JSON)
        if m == "always_429":
            return 429, {"Content-Type": "application/json"}, json_bytes({"error": {"type": "rate_limit_error", "message": "still limited"}})
        if m == "instream_429_then_sse":
            if n == 1:
                return 200, {"Content-Type": "text/event-stream"}, SSE_INSTREAM_429
            return 200, {"Content-Type": "text/event-stream"}, SSE_TEXT
        if m == "sse_ok_for_convert":
            return 200, {"Content-Type": "text/event-stream"}, SSE_TEXT
        if m == "responses_passthrough":
            return 200, {"Content-Type": "application/json"}, json_bytes({
                "id": "resp_passthrough1", "object": "response", "created_at": int(time.time()), "status": "completed",
                "model": "upstream-model", "output": [{"type": "message", "id": "m1", "status": "completed", "role": "assistant", "content": [{"type": "output_text", "text": "native ok", "annotations": []}]}],
                "usage": {"input_tokens": 3, "output_tokens": 2, "total_tokens": 5},
            })
        return 200, {"Content-Type": "application/json"}, json_bytes(ANTH_JSON)


def json_bytes(obj):
    return json.dumps(obj, ensure_ascii=False, separators=(",", ":")).encode("utf-8")


def parse_json_or_none(b):
    try:
        return json.loads(b.decode("utf-8"))
    except Exception:
        return None


def make_upstream(mode):
    state = MockState(mode)

    class QuietThreadingHTTPServer(ThreadingHTTPServer):
        daemon_threads = True

        def handle_error(self, request, client_address):
            # Benign disconnects when proxy/test clients close sockets
            return

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *args):
            pass

        def do_GET(self):
            self.handle_any()

        def do_POST(self):
            self.handle_any()

        def handle_any(self):
            length = int(self.headers.get("Content-Length", "0") or "0")
            body = self.rfile.read(length) if length else b""
            status, hdrs, payload = state.next_response(self.command, self.path, self.headers, body)
            self.send_response(status)
            for k, v in hdrs.items():
                self.send_header(k, v)
            self.send_header("Content-Length", str(len(payload)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.close_connection = True
            try:
                self.wfile.write(payload)
                self.wfile.flush()
            except Exception:
                pass

    srv = QuietThreadingHTTPServer(("127.0.0.1", 0), Handler)
    t = threading.Thread(target=srv.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
    t.start()
    return srv, state


def free_port():
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def http_request(port, method, path, headers=None, body=None, timeout=20):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    try:
        hdrs = dict(headers or {})
        if isinstance(body, (dict, list)):
            body = json_bytes(body)
            hdrs.setdefault("Content-Type", "application/json")
        elif isinstance(body, str):
            body = body.encode("utf-8")
        conn.request(method, path, body=body, headers=hdrs)
        resp = conn.getresponse()
        chunks = []
        # Read until EOF or deadline
        start = time.time()
        while True:
            try:
                chunk = resp.read1(65536)
            except socket.timeout:
                break
            if not chunk:
                break
            chunks.append(chunk)
            if sum(len(c) for c in chunks) > 8 * 1024 * 1024:
                break
            if time.time() - start > timeout:
                break
        raw = b"".join(chunks)
        ct = resp.getheader("Content-Type", "")
        status = resp.status
        parsed = None
        if "json" in ct and not raw.startswith(b"event:"):
            parsed = parse_json_or_none(raw)
        return {
            "status": status,
            "content_type": ct,
            "body_raw": raw,
            "json": parsed,
            "sse_events": parse_sse(raw) if b"data:" in raw else None,
        }
    finally:
        conn.close()


def parse_sse(raw):
    events = []
    text = raw.decode("utf-8", errors="replace").replace("\r\n", "\n")
    for block in text.split("\n\n"):
        block = block.strip("\n")
        if not block:
            continue
        ev = "message"
        datas = []
        for line in block.split("\n"):
            if line.startswith(":"):
                ev = "ping"
                datas.append(line)
            elif line.startswith("event:"):
                ev = line[6:].strip()
            elif line.startswith("data:"):
                d = line[5:].strip()
                datas.append(d)
        joined = "\n".join(datas)
        data_val = parse_json_or_none(joined.encode("utf-8")) if joined != "[DONE]" else "[DONE]"
        events.append({"event": ev, "data": data_val if data_val is not None else joined})
    return events


def normalize_json(val, volatile_keys):
    if isinstance(val, dict):
        out = {}
        for k, v in val.items():
            kl = k.lower()
            if k in volatile_keys or kl in volatile_keys:
                continue
            if kl in ("version",):
                continue
            out[k] = normalize_json(v, volatile_keys)
        return out
    if isinstance(val, list):
        return [normalize_json(v, volatile_keys) for v in val]
    return val


VOLATILE_KEYS = {
    "first_byte_ms", "ttfb_ms", "duration_ms", "ms", "avg_ms", "avg_first_byte_ms",
    "tps", "tokens_per_sec", "avg_tps", "started_at", "ended_at", "start_ms", "end_ms",
    "start_time", "end_time", "created_at", "created", "timestamp", "ts", "age_ms", "stage_ms",
    "attempt_ms", "elapsed_ms", "rate", "qps", "recent_latencies", "latency_samples",
}

MODEL_API_PATHS = {
    "/v1/messages", "/messages", "/v1/responses", "/responses",
    "/v1/chat/completions", "/chat/completions",
}


def iter_created_fields(val, path="body"):
    if isinstance(val, dict):
        for k, v in val.items():
            p = f"{path}.{k}"
            if k in ("created_at", "created") and isinstance(v, (int, float)) and not isinstance(v, bool):
                yield p, v
            else:
                yield from iter_created_fields(v, p)
    elif isinstance(val, list):
        for i, v in enumerate(val):
            yield from iter_created_fields(v, f"{path}[{i}]")


def iter_keyed_strings(val, wanted_keys):
    if isinstance(val, dict):
        for k, v in val.items():
            if k in wanted_keys and isinstance(v, str):
                yield k, v
            else:
                yield from iter_keyed_strings(v, wanted_keys)
    elif isinstance(val, list):
        for v in val:
            yield from iter_keyed_strings(v, wanted_keys)


def check_step_redline(step, r, violations):
    """Append any downstream-invisibility red-line violations found on target response `r`."""
    now_s = int(time.time())
    path = step.get("path", "")
    is_model_api = path in MODEL_API_PATHS or path.startswith("/v1/")
    if not is_model_api:
        return violations

    req_body = step.get("json") if isinstance(step.get("json"), dict) else {}
    req_stream = req_body.get("stream") is True
    ct = r.get("content_type", "") or ""
    if not req_stream and r.get("status") == 200 and "text/event-stream" in ct:
        violations.append(f"{path}: non-stream client received HTTP 200 text/event-stream")

    payloads = []
    if isinstance(r.get("json"), (dict, list)):
        payloads.append(("json", r["json"]))
    for e in (r.get("sse_events") or []):
        d = e.get("data")
        if isinstance(d, (dict, list)):
            payloads.append((f"sse:{e.get('event')}", d))

    for label, body in payloads:
        for loc, n in iter_created_fields(body, label):
            if n == 0 or not (now_s - 600 <= n <= now_s + 600):
                violations.append(
                    f"{path} {loc}: created_at/created must be a live current Unix timestamp (now={now_s}), got {n}"
                )
        for _k, s in iter_keyed_strings(body, {"encrypted_content"}):
            if "p429-ant-" in s or "p429" in s or "proxy429" in s:
                violations.append(f"{path} {label}: proxy brand/prefix in encrypted_content")
        for _k, s in iter_keyed_strings(body, {"id"}):
            if "p429" in s or "proxy429" in s:
                violations.append(f"{path} {label}: brand-marked id leaked downstream ({s})")

    for e in (r.get("sse_events") or []):
        d = e.get("data")
        if not isinstance(d, dict):
            continue
        t = d.get("type") or e.get("event")
        if t == "response.completed":
            resp = d.get("response") if isinstance(d.get("response"), dict) else {}
            if resp.get("status") == "incomplete":
                violations.append(f"{path}: response.completed emitted for status='incomplete'")
        if t == "response.failed":
            resp = d.get("response") if isinstance(d.get("response"), dict) else {}
            err = resp.get("error") if isinstance(resp.get("error"), dict) else {}
            if err.get("code") in ("rate_limit_error", "overloaded_error"):
                violations.append(
                    f"{path}: response.failed error.code uses non-OpenAI value {err.get('code')!r}"
                )
    return violations


def normalize_response(r, replacements=None):
    replacements = replacements or []

    def subst(s):
        if not isinstance(s, str):
            return s
        for old, new in replacements:
            if old:
                s = s.replace(old, new)
        return s

    def norm_strs(val):
        if isinstance(val, str):
            return subst(val)
        if isinstance(val, list):
            return [norm_strs(v) for v in val]
        if isinstance(val, dict):
            return {k: norm_strs(v) for k, v in val.items()}
        return val

    out = {
        "status": r["status"],
        "is_sse": "text/event-stream" in r["content_type"],
    }
    if r["sse_events"] is not None and "text/event-stream" in r["content_type"]:
        evs = []
        for e in r["sse_events"]:
            d = normalize_json(e["data"], VOLATILE_KEYS) if isinstance(e["data"], (dict, list)) else e["data"]
            evs.append({"event": e["event"], "data": norm_strs(d)})
        out["sse"] = evs
    elif r["json"] is not None:
        out["json"] = norm_strs(normalize_json(r["json"], VOLATILE_KEYS))
    else:
        raw = subst(r["body_raw"].decode("utf-8", errors="replace"))
        out["body_len"] = len(raw)
        out["body_sha"] = __import__("hashlib").sha256(raw.encode("utf-8")).hexdigest()
    return out


SCENARIOS = [
    {
        "name": "anthropic_nonstream_ok",
        "cfg": {"max_retries": 2},
        "upstream": "ok_json",
        "steps": [{"method": "POST", "path": "/v1/messages", "json": {"model": "claude-sonnet-4-5", "max_tokens": 128, "messages": [{"role": "user", "content": "hi"}]}}],
    },
    {
        "name": "anthropic_stream_ok",
        "cfg": {"max_retries": 2},
        "upstream": "sse_text",
        "steps": [{"method": "POST", "path": "/v1/messages", "json": {"model": "claude-sonnet-4-5", "max_tokens": 128, "stream": True, "messages": [{"role": "user", "content": "hi"}]}}],
    },
    {
        "name": "retry_429_then_ok",
        "cfg": {"max_retries": 4, "base_delay_s": 0.05, "max_delay_s": 0.2, "respect_retry_after": True},
        "upstream": "flaky_429_then_ok",
        "steps": [{"method": "POST", "path": "/v1/messages", "json": {"model": "claude-sonnet-4-5", "max_tokens": 64, "messages": [{"role": "user", "content": "hi"}]}}],
    },
    {
        "name": "always_429_exhausts_budget",
        "cfg": {"max_retries": 1, "base_delay_s": 0.05, "max_delay_s": 0.1},
        "upstream": "always_429",
        "steps": [{"method": "POST", "path": "/v1/messages", "json": {"model": "claude-sonnet-4-5", "max_tokens": 64, "messages": [{"role": "user", "content": "hi"}]}}],
    },
    {
        "name": "instream_200_rate_limit_retry",
        "cfg": {"max_retries": 3, "base_delay_s": 0.05, "max_delay_s": 0.1, "ping_interval_s": 1},
        "upstream": "instream_429_then_sse",
        "steps": [{"method": "POST", "path": "/v1/messages", "json": {"model": "claude-sonnet-4-5", "max_tokens": 64, "stream": True, "messages": [{"role": "user", "content": "hi"}]}}],
    },
    {
        "name": "convert_all_to_stream_nonstream_client",
        "cfg": {"convertAlltoStream": True, "max_retries": 1},
        "upstream": "sse_ok_for_convert",
        "steps": [{"method": "POST", "path": "/v1/messages", "json": {"model": "claude-sonnet-4-5", "max_tokens": 64, "stream": False, "messages": [{"role": "user", "content": "hi"}]}}],
    },
    {
        "name": "route_model_and_api_rewrite",
        "cfg": {
            "upstream": "UPSTREAM_PLACEHOLDER",
            "routes": [{"pattern": "claude-*", "url": "UPSTREAM_PLACEHOLDER/v1route", "api": "sk-route-secret", "model": "remapped-model-x"}],
            "max_retries": 1,
        },
        "upstream": "ok_json",
        "steps": [{"method": "POST", "path": "/v1/messages", "headers": {"Authorization": "Bearer client-tok"}, "json": {"model": "claude-sonnet-4-5", "max_tokens": 64, "messages": [{"role": "user", "content": "hi"}]}}],
    },
    {
        "name": "classifier_thinking_off",
        "cfg": {
            "upstream": "UPSTREAM_PLACEHOLDER",
            "classifier_route": {"url": "UPSTREAM_PLACEHOLDER/cls", "classifier_thinking": "off"},
            "max_retries": 1,
        },
        "upstream": "ok_json",
        "steps": [{"method": "POST", "path": "/v1/messages", "json": {
            "model": "claude-sonnet-4-5", "max_tokens": 200,
            "system": "You are a security monitor checking commands. Reply YES or NO.",
            "thinking": {"type": "enabled", "budget_tokens": 100},
            "messages": [{"role": "user", "content": "ls"}],
        }}],
    },
    {
        "name": "convert_off_to_low_all_strip_thinking",
        "cfg": {
            "upstream": "UPSTREAM_PLACEHOLDER",
            "convertOff2Low": "all",
            "routes": [{"pattern": "*", "convertOff2Low": "all"}],
            "max_retries": 1,
        },
        "upstream": "sse_thinking",
        "steps": [{"method": "POST", "path": "/v1/messages", "json": {
            "model": "glm-4.7", "max_tokens": 512, "stream": True,
            "thinking": {"type": "disabled"},
            "messages": [{"role": "user", "content": "hi"}],
        }}],
    },
    {
        "name": "responses_to_anthropic_stream",
        "cfg": {"responses_listen": "RESP_PORT_PLACEHOLDER", "max_retries": 1},
        "upstream": "sse_text",
        "steps": [{"port_kind": "responses", "method": "POST", "path": "/v1/responses", "json": {
            "model": "gpt-5", "stream": True, "input": "say hi", "reasoning": {"effort": "low"},
        }}],
    },
    {
        "name": "responses_to_anthropic_nonstream",
        "cfg": {"responses_listen": "RESP_PORT_PLACEHOLDER", "max_retries": 1},
        "upstream": "ok_json",
        "steps": [{"port_kind": "responses", "method": "POST", "path": "/v1/responses", "json": {
            "model": "gpt-5", "stream": False, "input": [{"role": "user", "content": [{"type": "input_text", "text": "hi"}]}],
        }}],
    },
    {
        "name": "chat_completions_stream",
        "cfg": {"responses_listen": "RESP_PORT_PLACEHOLDER", "max_retries": 1},
        "upstream": "sse_text",
        "steps": [{"port_kind": "responses", "method": "POST", "path": "/v1/chat/completions", "json": {
            "model": "grok-4.6", "stream": True, "stream_options": {"include_usage": True}, "messages": [{"role": "user", "content": "hi"}],
        }}],
    },
    {
        "name": "chat_completions_nonstream",
        "cfg": {"responses_listen": "RESP_PORT_PLACEHOLDER", "max_retries": 1},
        "upstream": "ok_json",
        "steps": [{"port_kind": "responses", "method": "POST", "path": "/v1/chat/completions", "json": {
            "model": "grok-4.6", "stream": False, "messages": [{"role": "user", "content": "hi"}],
        }}],
    },
    {
        "name": "url_response_api_native_passthrough",
        "cfg": {
            "upstream": "UPSTREAM_PLACEHOLDER",
            "responses_listen": "RESP_PORT_PLACEHOLDER",
            "routes": [{"pattern": "gpt-*", "url_response_api": "UPSTREAM_PLACEHOLDER/openai/v1"}],
            "max_retries": 1,
        },
        "upstream": "responses_passthrough",
        "steps": [{"port_kind": "responses", "method": "POST", "path": "/v1/responses", "json": {
            "model": "gpt-5", "stream": False, "input": "hi",
        }}],
    },
    {
        "name": "console_endpoints_and_scripts",
        "cfg": {"upstream": "UPSTREAM_PLACEHOLDER", "max_retries": 1},
        "upstream": "ok_json",
        "steps": [
            {"method": "GET", "path": "/__logs", "skip_body": True},
            {"method": "GET", "path": "/__codexsetup.ps1?base=http%3A%2F%2F127.0.0.1%3A8081%2Fv1&ctx=131072&compact=90"},
            {"method": "GET", "path": "/__groksetup.sh?base=http%3A%2F%2F127.0.0.1%3A8081%2Fv1"},
            {"method": "GET", "path": "/__claudesetup.ps1"},
            {"method": "GET", "path": "/__uilang"},
            {"method": "POST", "path": "/__uilang", "json": {"lang": "en"}},
            {"method": "GET", "path": "/__uilang"},
            {"method": "GET", "path": "/__config"},
            {"method": "GET", "path": "/__configs"},
            {"method": "GET", "path": "/__recentflights"},
            {"method": "POST", "path": "/v1/messages", "json": {"model": "claude-sonnet-4-5", "max_tokens": 64, "messages": [{"role": "user", "content": "track me"}]}},
            {"method": "GET", "path": "/__flight?id=1", "normalize_keys": True},
            {"method": "GET", "path": "/__flightreq?id=1"},
            {"method": "POST", "path": "/__resetstats"},
            {"method": "POST", "path": "/__clearlogs"},
        ],
    },
]


def deep_fill(val, upstream_url, resp_port):
    if isinstance(val, str):
        return val.replace("UPSTREAM_PLACEHOLDER", upstream_url).replace("RESP_PORT_PLACEHOLDER", f"127.0.0.1:{resp_port}")
    if isinstance(val, list):
        return [deep_fill(v, upstream_url, resp_port) for v in val]
    if isinstance(val, dict):
        return {k: deep_fill(v, upstream_url, resp_port) for k, v in val.items()}
    return val


class ProxyInstance:
    def __init__(self, exe_path, cfg_extra, upstream_url, tag):
        self.exe_path = exe_path
        self.tag = tag
        self.upstream_url = upstream_url
        self.tmp = tempfile.TemporaryDirectory(prefix=f"p429-{tag}-")
        self.main_port = free_port()
        self.resp_port = free_port()
        # Ensure distinct ports
        while self.resp_port == self.main_port:
            self.resp_port = free_port()

        base_cfg = {
            "listen": f"127.0.0.1:{self.main_port}",
            "upstream": upstream_url,
            "max_retries": 2,
            "base_delay_s": 0.05,
            "max_delay_s": 0.2,
            "total_budget_s": 30,
            "upstream_header_timeout_s": 10,
            "ping_interval_s": 1,
            "retry_status_codes": [429, 500, 502, 503, 504],
            "respect_retry_after": True,
        }
        merged = dict(base_cfg)
        merged.update(cfg_extra or {})
        merged = deep_fill(merged, upstream_url, self.resp_port)
        merged["listen"] = f"127.0.0.1:{self.main_port}"

        self.cfg_path = pathlib.Path(self.tmp.name) / "config.json"
        self.cfg_path.write_text(json.dumps(merged, indent=2, ensure_ascii=False), encoding="utf-8")
        self.log_path = pathlib.Path(self.tmp.name) / "stdout.log"
        self.log_fh = self.log_path.open("wb")
        self.proc = subprocess.Popen(
            [str(exe_path), "-config", str(self.cfg_path), "-no-tray"],
            cwd=self.tmp.name,
            stdout=self.log_fh,
            stderr=subprocess.STDOUT,
        )
        self.wait_ready()

    def wait_ready(self, timeout_s=15.0):
        deadline = time.time() + timeout_s
        while time.time() < deadline:
            if self.proc.poll() is not None:
                raise RuntimeError(f"proxy exited early (code {self.proc.returncode}); log:\n{self.log_path.read_text(encoding='utf-8', errors='replace')[-3000:]}")
            try:
                r = http_request(self.main_port, "GET", "/__uilang", timeout=2)
                if r["status"] in (200, 403):
                    # Also wait for responses listener if configured
                    cfg = json.loads(self.cfg_path.read_text(encoding="utf-8"))
                    if cfg.get("responses_listen"):
                        try:
                            http_request(self.resp_port, "GET", "/nonexistent-probe", timeout=1)
                        except Exception:
                            time.sleep(0.1)
                            continue
                    return
            except Exception:
                pass
            time.sleep(0.1)
        raise TimeoutError(f"proxy {self.tag} did not become ready on port {self.main_port}")

    def close(self):
        try:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5)
        finally:
            self.log_fh.close()
            self.tmp.cleanup()


def run_scenario(exe_path, scenario, cfg_override=None, tag="run", redline_out=None):
    upstream_srv, state = make_upstream(scenario["upstream"])
    upstream_url = f"http://127.0.0.1:{upstream_srv.server_address[1]}"
    cfg_extra = dict(scenario["cfg"])
    if cfg_override:
        cfg_extra.update(cfg_override)
    inst = ProxyInstance(exe_path, cfg_extra, upstream_url, tag)
    replacements = [
        (str(inst.tmp.name), "TMP_DIR"),
        (str(inst.tmp.name).replace("\\", "\\\\"), "TMP_DIR"),
        (inst.tmp.name.replace("\\", "/"), "TMP_DIR"),
        (f"127.0.0.1:{inst.main_port}", "MAIN_ADDR"),
        (f"127.0.0.1:{inst.resp_port}", "RESP_ADDR"),
        (upstream_url, "UPSTREAM_URL"),
    ]
    results = []
    try:
        for step in scenario["steps"]:
            port = inst.resp_port if step.get("port_kind") == "responses" else inst.main_port
            try:
                r = http_request(port, step["method"], step["path"], step.get("headers"), step.get("json"))
            except Exception as e:
                results.append({"error": f"request failed: {e!r}"})
                continue
            if step.get("skip_body"):
                results.append({"status": r["status"], "content_type": r["content_type"]})
                continue
            if redline_out is not None:
                check_step_redline(step, r, redline_out)
            results.append(normalize_response(r, replacements))
        # Small settle for async flight archiving
        time.sleep(0.25)
        upstream_requests = list(state.requests)
        return {"steps": results, "upstream_calls": len(upstream_requests), "upstream_requests": upstream_requests}
    finally:
        inst.close()
        upstream_srv.shutdown()
        upstream_srv.server_close()


def diff_values(a, b, path=""):
    diffs = []
    if type(a) != type(b):
        # int/float equivalence
        if isinstance(a, (int, float)) and isinstance(b, (int, float)) and a == b:
            return []
        diffs.append(f"{path}: type {type(a).__name__} vs {type(b).__name__} ({str(a)[:120]!r} vs {str(b)[:120]!r})")
        return diffs
    if isinstance(a, dict):
        keys = set(a.keys()) | set(b.keys())
        for k in sorted(keys):
            if k not in a:
                diffs.append(f"{path}.{k}: missing in A (present in B: {str(b[k])[:120]})")
            elif k not in b:
                diffs.append(f"{path}.{k}: present in A ({str(a[k])[:120]}) but missing in B")
            else:
                diffs.extend(diff_values(a[k], b[k], f"{path}.{k}"))
    elif isinstance(a, list):
        if len(a) != len(b):
            diffs.append(f"{path}: list len {len(a)} vs {len(b)}")
        else:
            for i, (x, y) in enumerate(zip(a, b)):
                diffs.extend(diff_values(x, y, f"{path}[{i}]"))
    else:
        if a != b:
            sa, sb = str(a), str(b)
            diffs.append(f"{path}: {sa[:200]!r} != {sb[:200]!r}")
    return diffs


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--self-test", action="store_true", help="run negative and positive controls against --reference")
    ap.add_argument(
        "--allow-legacy-diff",
        action="store_true",
        help="allow non-zero reference-vs-target diffs (e.g. against pre-red-line Go v2026.12.22.1); still fails on target red-line violations",
    )
    ap.add_argument("--target", help="target proxy binary path")
    ap.add_argument("--reference", required=True, help="reference proxy binary path (e.g. a released proxy429 executable)")
    ap.add_argument("--scenarios", nargs="*", help="subset of scenario names")
    ap.add_argument("--report", help="write JSON report to path")
    args = ap.parse_args()

    selected = SCENARIOS
    if args.scenarios:
        sel = set(args.scenarios)
        selected = [s for s in SCENARIOS if s["name"] in sel]

    if not args.self_test and not args.target:
        ap.error("specify --self-test or --target")

    ref_exe = args.reference
    target_exe = ref_exe if args.self_test else args.target
    for label, exe in (("--reference", ref_exe), ("--target", target_exe)):
        if not pathlib.Path(exe).is_file():
            ap.error(f"{label} binary not found: {exe}")

    report = {
        "scenarios": [],
        "total_diffs": 0,
        "target_redline_violations": [],
        "negative_control_pass": None,
        "positive_control_pass": None,
        "redline_control_pass": None,
    }

    for sc in selected:
        print(f"[scenario] {sc['name']} ...", flush=True)
        t0 = time.time()
        ref_res = run_scenario(ref_exe, sc, tag="ref")
        tgt_viol: list[str] = []
        tgt_res = run_scenario(target_exe, sc, tag="tgt", redline_out=tgt_viol)
        for v in tgt_viol:
            report["target_redline_violations"].append(f"{sc['name']}: {v}")
        d = diff_values(ref_res, tgt_res, path=sc["name"])
        dt = time.time() - t0
        print(f"  diffs: {len(d)} ({dt:.2f}s)")
        for line in d[:8]:
            print(f"    {line}")
        report["scenarios"].append({
            "name": sc["name"],
            "diff_count": len(d),
            "diffs": d[:200],
            "ref": ref_res if len(d) > 0 else None,
            "tgt": tgt_res if len(d) > 0 else None,
        })
        report["total_diffs"] += len(d)

    if args.self_test:
        nc_ok = report["total_diffs"] == 0
        report["negative_control_pass"] = nc_ok
        print(f"[negative control] reference vs reference total diffs = {report['total_diffs']} -> {'PASS' if nc_ok else 'FAIL'}")
        # Positive control: alter max_retries on retry_429_then_ok so fewer upstream calls happen
        sc = next(s for s in SCENARIOS if s["name"] == "retry_429_then_ok")
        base_ref = run_scenario(ref_exe, sc, tag="pc-ref")
        altered = run_scenario(ref_exe, sc, cfg_override={"max_retries": 0}, tag="pc-alt")
        pc_diffs = diff_values(base_ref, altered, path="positive_control")
        pc_ok = len(pc_diffs) > 0
        report["positive_control_pass"] = pc_ok
        print(f"[positive control] altered max_retries produced {len(pc_diffs)} diffs -> {'PASS (detected)' if pc_ok else 'FAIL (missed!)'}")

        # Red-line detector controls: synthetic violating responses must be caught and a clean one must pass.
        v_nonstream_sse: list[str] = []
        check_step_redline(
            {"path": "/v1/messages", "json": {"model": "m"}},
            {"status": 200, "content_type": "text/event-stream", "json": None, "sse_events": [{"event": "ping", "data": {"type": "ping"}}]},
            v_nonstream_sse,
        )
        v_zero_ts: list[str] = []
        check_step_redline(
            {"path": "/v1/messages", "json": {}},
            {"status": 200, "content_type": "application/json", "json": {"created_at": 0}, "sse_events": None},
            v_zero_ts,
        )
        v_zero_created: list[str] = []
        check_step_redline(
            {"path": "/v1/chat/completions", "json": {"model": "m", "stream": False}},
            {"status": 200, "content_type": "application/json", "json": {"id": "chatcmpl_abc", "object": "chat.completion", "created": 0, "choices": []}, "sse_events": None},
            v_zero_created,
        )
        v_incomplete: list[str] = []
        check_step_redline(
            {"path": "/v1/responses", "json": {"stream": True}},
            {"status": 200, "content_type": "text/event-stream", "json": None, "sse_events": [{"event": "response.completed", "data": {"type": "response.completed", "response": {"status": "incomplete"}}}]},
            v_incomplete,
        )
        v_failed_code: list[str] = []
        check_step_redline(
            {"path": "/v1/responses", "json": {"stream": True}},
            {"status": 200, "content_type": "text/event-stream", "json": None, "sse_events": [{"event": "response.failed", "data": {"type": "response.failed", "response": {"status": "failed", "error": {"code": "rate_limit_error"}}}}]},
            v_failed_code,
        )
        v_brand: list[str] = []
        check_step_redline(
            {"path": "/v1/responses", "json": {"stream": True}},
            {"status": 200, "content_type": "application/json", "json": {"id": "resp_p429_1", "output": [{"encrypted_content": "p429-ant-thinking-v1:abc"}]}, "sse_events": None},
            v_brand,
        )
        v_clean: list[str] = []
        check_step_redline(
            {"path": "/v1/responses", "json": {"stream": False}},
            {"status": 200, "content_type": "application/json", "json": {"id": "resp_abc", "created_at": int(time.time()), "status": "completed", "output": []}, "sse_events": None},
            v_clean,
        )
        rc_ok = all(len(x) > 0 for x in (v_nonstream_sse, v_zero_ts, v_zero_created, v_incomplete, v_failed_code, v_brand)) and len(v_clean) == 0
        report["redline_control_pass"] = rc_ok
        print(f"[redline detector controls] positive catches + clean pass -> {'PASS' if rc_ok else 'FAIL'}")

    if args.report:
        pathlib.Path(args.report).write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")

    n_redline = len(report["target_redline_violations"])
    print(f"[target red-line violations] {n_redline}" + (f" (first: {report['target_redline_violations'][0]})" if n_redline else ""))
    ok = True
    if args.self_test:
        ok = bool(report["negative_control_pass"] and report["positive_control_pass"] and report["redline_control_pass"]) and n_redline == 0
    else:
        ok = (report["total_diffs"] == 0 or args.allow_legacy_diff) and n_redline == 0
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
