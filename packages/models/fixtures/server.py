#!/usr/bin/env python3
"""A stand-in for the two model APIs on 127.0.0.1, for the package's tests only.

usage: server.py PORT LOG [CERTIFICATE KEY]   (PEM files, to answer over TLS)

The response shapes follow the examples in the pages listed in ../README.md. The first part of the
path names a scenario: /<scenario>/v1/messages (Anthropic) or /<scenario>/chat/completions
(OpenAI-compatible). Every request is appended to LOG as one JSON line. It prints "ready" when it
listens.
"""

import json
import socketserver
import ssl
import sys
import time

KEY = "test-key-7f3a9c"
COUNTS = {}


def sse(events):
    """Named events the way the Anthropic stream writes them."""
    out = []
    for name, data in events:
        out.append(f"event: {name}\ndata: {json.dumps(data)}\n\n")
    return "".join(out).encode()


def data_only(chunks, done=True):
    out = [f"data: {json.dumps(chunk)}\n\n" for chunk in chunks]
    if done:
        out.append("data: [DONE]\n\n")
    return "".join(out).encode()


def message(content, stop="end_turn", usage=None):
    return {
        "id": "msg_01Fixture",
        "type": "message",
        "role": "assistant",
        "model": "fixture-model",
        "content": content,
        "stop_reason": stop,
        "stop_sequence": None,
        "usage": usage or {"input_tokens": 25, "output_tokens": 15, "cache_read_input_tokens": 3},
    }


def completion(msg, finish="stop"):
    return {
        "id": "chatcmpl-fixture",
        "object": "chat.completion",
        "created": 1,
        "model": "fixture-model",
        "choices": [{"index": 0, "message": msg, "finish_reason": finish, "logprobs": None}],
        "usage": {
            "prompt_tokens": 19,
            "completion_tokens": 10,
            "total_tokens": 29,
            "prompt_tokens_details": {"cached_tokens": 4},
        },
    }


def anthropic_error(kind, text, details=None):
    error = {"type": kind, "message": text}
    if details:
        error["details"] = details
    return {"type": "error", "error": error, "request_id": "req_fixture"}


def openai_error(kind, text):
    return {"error": {"message": text, "type": kind, "code": None, "param": None}}


ANTHROPIC_STREAM = [
    ("message_start", {"type": "message_start", "message": {
        "id": "msg_stream", "type": "message", "role": "assistant", "content": [],
        "model": "fixture-model", "stop_reason": None, "stop_sequence": None,
        "usage": {"input_tokens": 472, "output_tokens": 2}}}),
    ("content_block_start", {"type": "content_block_start", "index": 0,
                             "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
    ("content_block_delta", {"type": "content_block_delta", "index": 0,
                             "delta": {"type": "thinking_delta", "thinking": "Weather, then."}}),
    ("content_block_delta", {"type": "content_block_delta", "index": 0,
                             "delta": {"type": "signature_delta", "signature": "EqQBCgIYAhIM"}}),
    ("content_block_stop", {"type": "content_block_stop", "index": 0}),
    ("content_block_start", {"type": "content_block_start", "index": 1,
                             "content_block": {"type": "text", "text": ""}}),
    ("ping", {"type": "ping"}),
    ("content_block_delta", {"type": "content_block_delta", "index": 1,
                             "delta": {"type": "text_delta", "text": "Okay, "}}),
    ("content_block_delta", {"type": "content_block_delta", "index": 1,
                             "delta": {"type": "text_delta", "text": "checking é\u2603."}}),
    ("content_block_delta", {"type": "content_block_delta", "index": 1,
                             "delta": {"type": "citations_delta", "citation": {"type": "char_location", "cited_text": "x"}}}),
    ("content_block_stop", {"type": "content_block_stop", "index": 1}),
    ("an_event_added_later", {"type": "an_event_added_later", "surprise": True}),
    ("content_block_start", {"type": "content_block_start", "index": 2, "content_block": {
        "type": "tool_use", "id": "toolu_01T", "name": "get_weather", "input": {}}}),
    ("content_block_delta", {"type": "content_block_delta", "index": 2,
                             "delta": {"type": "input_json_delta", "partial_json": ""}}),
    ("content_block_delta", {"type": "content_block_delta", "index": 2,
                             "delta": {"type": "input_json_delta", "partial_json": "{\"location\":"}}),
    ("content_block_delta", {"type": "content_block_delta", "index": 2,
                             "delta": {"type": "input_json_delta", "partial_json": " \"San Francisco, CA\"}"}}),
    ("content_block_stop", {"type": "content_block_stop", "index": 2}),
    ("message_delta", {"type": "message_delta", "delta": {"stop_reason": "tool_use", "stop_sequence": None},
                       "usage": {"output_tokens": 89}}),
    ("message_stop", {"type": "message_stop"}),
]


def chunk(delta=None, finish=None, usage=None, choices=True):
    body = {"id": "chatcmpl-stream", "object": "chat.completion.chunk", "created": 1, "model": "fixture-model"}
    body["choices"] = [{"index": 0, "delta": delta or {}, "finish_reason": finish}] if choices else []
    body["usage"] = usage
    return body


OPENAI_STREAM = [
    chunk({"role": "assistant", "content": ""}),
    chunk({"content": "Okay, "}),
    chunk({"content": "checking é\u2603."}),
    chunk({"tool_calls": [{"index": 0, "id": "call_a", "type": "function",
                           "function": {"name": "get_weather", "arguments": ""}}]}),
    chunk({"tool_calls": [{"index": 0, "function": {"arguments": "{\"location\":"}}]}),
    chunk({"tool_calls": [{"index": 1, "id": "call_b", "type": "function",
                           "function": {"name": "get_time", "arguments": "{}"}}]}),
    chunk({"tool_calls": [{"index": 0, "function": {"arguments": " \"Paris\"}"}}]}),
    chunk({}, finish="tool_calls"),
    chunk(choices=False, usage={"prompt_tokens": 9, "completion_tokens": 12, "total_tokens": 21}),
]


class Handler(socketserver.StreamRequestHandler):
    def send(self, status, body, headers=None, content_type="application/json"):
        if not isinstance(body, bytes):
            body = json.dumps(body).encode()
        head = f"HTTP/1.1 {status} X\r\ncontent-type: {content_type}\r\ncontent-length: {len(body)}\r\nconnection: close\r\n"
        for name, value in (headers or {}).items():
            head += f"{name}: {value}\r\n"
        self.wfile.write(head.encode() + b"\r\n" + body)

    def stream(self, body, step=7, end=True, chunked=True):
        """Sends `body` as an event stream, `step` bytes to a chunk, flushing each."""
        head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n"
        if chunked:
            head += "transfer-encoding: chunked\r\n"
        self.wfile.write(head.encode() + b"\r\n")
        for start in range(0, len(body), step):
            piece = body[start:start + step]
            if chunked:
                piece = f"{len(piece):x}\r\n".encode() + piece + b"\r\n"
            self.wfile.write(piece)
            self.wfile.flush()
        if chunked and end:
            self.wfile.write(b"0\r\n\r\n")

    def handle(self):
        line = self.rfile.readline().decode("latin-1")
        if not line:
            return
        method, path, _ = line.split(" ", 2)
        headers = {}
        while True:
            header = self.rfile.readline().decode("latin-1").strip()
            if not header:
                break
            name, _, value = header.partition(":")
            headers[name.strip().lower()] = value.strip()
        raw = self.rfile.read(int(headers.get("content-length", "0")))
        body = json.loads(raw) if raw else None
        parts = path.strip("/").split("/")
        scenario = parts[0]
        openai = parts[-1] == "completions"
        # Each API counts a scenario for itself.
        counted = scenario + (":openai" if openai else "")
        COUNTS[counted] = COUNTS.get(counted, 0) + 1
        count = COUNTS[counted]
        with open(self.server.log, "a", encoding="utf-8") as log:
            log.write(json.dumps({"scenario": scenario, "path": path, "headers": headers, "body": body}) + "\n")
        try:
            self.answer(scenario, openai, count, headers, body)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def answer(self, scenario, openai, count, headers, body):
        error = openai_error if openai else anthropic_error
        if scenario == "count":
            return self.send(200, {"counts": COUNTS})
        if scenario == "unauthorized" or (scenario != "nokey" and headers.get("authorization") != f"Bearer {KEY}"):
            # A server that repeats the key back, which the package must not pass on.
            sent = headers.get("authorization", "").replace("Bearer ", "")
            return self.send(401, error("authentication_error", f"invalid key {sent}"))
        if scenario == "nokey":
            return self.send(200, completion({"role": "assistant", "content": "no key needed"}))
        if scenario == "plain":
            if openai:
                return self.send(200, completion({"role": "assistant", "content": "Hello!", "refusal": None, "annotations": []}))
            return self.send(200, message([{"type": "text", "text": "Hello!"}]))
        if scenario == "tools":
            if count == 1:
                if openai:
                    return self.send(200, completion({"role": "assistant", "content": None, "tool_calls": [
                        {"id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"location\": \"Paris\"}"}},
                        {"id": "call_2", "type": "function", "function": {"name": "missing", "arguments": "not json"}}]}, "tool_calls"))
                return self.send(200, message([
                    {"type": "thinking", "thinking": "", "signature": "sig-1"},
                    {"type": "text", "text": "I'll check."},
                    {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {"location": "Paris"}},
                    {"type": "tool_use", "id": "toolu_2", "name": "missing", "input": {}}], "tool_use"))
            said = json.dumps(body["messages"])
            if openai:
                results = [m for m in body["messages"] if m["role"] == "tool"]
                return self.send(200, completion({"role": "assistant", "content": "; ".join(f"{m['tool_call_id']}={m['content']}" for m in results)}))
            results = body["messages"][-1]["content"]
            kept = "sig-1" in said
            answer = "; ".join(f"{r['tool_use_id']}={r['content']}{' (error)' if r.get('is_error') else ''}" for r in results)
            return self.send(200, message([{"type": "text", "text": answer + (" thinking kept" if kept else "")}]))
        if scenario == "loop":
            return self.send(200, message([{"type": "tool_use", "id": f"toolu_{count}", "name": "get_weather", "input": {"location": "x"}}], "tool_use"))
        if scenario == "flaky":
            if count == 1:
                return self.send(500, error("api_error", "boom"))
            return self.send(200, message([{"type": "text", "text": f"after {count}"}]))
        if scenario == "ratelimit":
            if count == 1:
                return self.send(429, error("rate_limit_error", "slow down"), {"retry-after": "1"})
            return self.send(200, message([{"type": "text", "text": f"after {count}"}]))
        if scenario == "ratelong":
            return self.send(429, error("rate_limit_error", "much too fast"), {"retry-after": "7200"})
        if scenario == "overloaded":
            if openai:
                return self.send(503, openai_error("service_unavailable_error", "overloaded"), {"retry-after-ms": "1"})
            return self.send(529, anthropic_error("overloaded_error", "Overloaded"))
        if scenario == "spendcap":
            return self.send(429, anthropic_error("rate_limit_error", "You have reached your API usage limits", {"error_code": "enforced_spend_limit_reached"}))
        if scenario == "noretry":
            return self.send(500, error("api_error", "do not ask again"), {"x-should-retry": "false"})
        if scenario == "badrequest":
            return self.send(400, error("invalid_request_error", "max_tokens is required"))
        if scenario == "html":
            return self.send(502, b"<html>bad gateway</html>", content_type="text/html")
        if scenario == "malformed":
            return self.send(200, b'{"type": "message", "content": [')
        if scenario == "huge":
            return self.send(200, message([{"type": "text", "text": "x" * 300000}]))
        if scenario == "slow":
            time.sleep(1.5)
            return self.send(200, message([{"type": "text", "text": "late"}]))
        if scenario == "stream":
            if openai:
                return self.stream(data_only(OPENAI_STREAM))
            return self.stream(sse(ANTHROPIC_STREAM))
        if scenario == "streamcrlf":
            text = data_only(OPENAI_STREAM) if openai else sse(ANTHROPIC_STREAM)
            return self.stream(b": a comment\n\n".replace(b"\n", b"\r\n") + text.replace(b"\n", b"\r\n"), step=1, chunked=False)
        if scenario == "nodone":
            return self.stream(data_only(OPENAI_STREAM, done=False))
        if scenario == "cut":
            # The connection drops in the middle of an event.
            return self.stream(sse(ANTHROPIC_STREAM[:9])[:-20], end=False)
        if scenario == "short":
            # A complete response that stops before the stream's last event.
            return self.stream(data_only(OPENAI_STREAM[:3], done=False) if openai else sse(ANTHROPIC_STREAM[:9]))
        if scenario == "errorevent":
            if openai:
                return self.stream(data_only(OPENAI_STREAM[:2] + [openai_error("server_error", "it broke")], done=False))
            return self.stream(sse(ANTHROPIC_STREAM[:8] + [("error", anthropic_error("overloaded_error", "Overloaded"))]))
        if scenario == "baddata":
            return self.stream(b"event: message_start\ndata: {nope\n\n")
        if scenario == "streambusy":
            if count == 1:
                return self.send(529, error("overloaded_error", "Overloaded"))
            return self.stream(sse(ANTHROPIC_STREAM))
        if scenario == "streamstall":
            self.wfile.write(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n")
            self.wfile.flush()
            time.sleep(1.5)
            return None
        return self.send(404, error("not_found_error", f"no scenario {scenario}"))


class Server(socketserver.ThreadingMixIn, socketserver.TCPServer):
    allow_reuse_address = True
    daemon_threads = True


if __name__ == "__main__":
    with Server(("127.0.0.1", int(sys.argv[1])), Handler) as server:
        server.log = sys.argv[2]
        if len(sys.argv) > 3:
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.load_cert_chain(sys.argv[3], sys.argv[4])
            server.socket = context.wrap_socket(server.socket, server_side=True)
        print("ready", flush=True)
        server.serve_forever()
