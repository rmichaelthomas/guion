import json
import re
import signal
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

NOT_FOUND = (404, {"error": "not found"})
BAD_REQUEST = (400, {"error": "bad request"})


def sum_numbers(raw):
    try:
        data = json.loads(raw)
    except (ValueError, RecursionError):
        return BAD_REQUEST
    numbers = data.get("numbers") if isinstance(data, dict) else None
    # type() rather than isinstance(): true/false are not integers here.
    if not isinstance(numbers, list) or any(type(n) is not int for n in numbers):
        return BAD_REQUEST
    return 200, {"sum": sum(numbers)}


class Handler(BaseHTTPRequestHandler):
    def __getattr__(self, name):
        # The base class looks up do_<METHOD>; route every method through one place.
        if name.startswith("do_"):
            return self.respond
        raise AttributeError(name)

    def read_body(self):
        try:
            length = int(self.headers.get("Content-Length", 0))
        except ValueError:
            return b""
        return self.rfile.read(length) if length > 0 else b""

    def route(self, body):
        if self.command == "GET":
            if self.path == "/health":
                return 200, {"status": "ok"}
            match = re.fullmatch(r"/items/(-?[0-9]+)", self.path)
            if match:
                item = self.server.items.get(int(match[1]))
                return NOT_FOUND if item is None else (200, item)
        elif self.command == "POST" and self.path == "/sum":
            return sum_numbers(body)
        return NOT_FOUND

    def respond(self):
        self.reply(*self.route(self.read_body()))

    def reply(self, status, payload):
        data = (json.dumps(payload) + "\n").encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    def send_error(self, code, message=None, explain=None):
        # Malformed requests are rejected by the base class; keep those JSON too.
        self.reply(code, {"error": "bad request"})

    def log_message(self, format, *args):
        pass


def stop(signum, frame):
    sys.exit(0)


def main():
    if len(sys.argv) != 3 or sys.argv[1] != "serve":
        sys.exit("usage: main.py serve PORT")
    # Integers of any length are valid input and output.
    if hasattr(sys, "set_int_max_str_digits"):
        sys.set_int_max_str_digits(0)
    with open("items.json", encoding="utf-8") as f:
        items = {item["id"]: item for item in json.load(f)}
    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    with ThreadingHTTPServer(("127.0.0.1", int(sys.argv[2])), Handler) as server:
        server.items = items
        server.serve_forever()


if __name__ == "__main__":
    main()
