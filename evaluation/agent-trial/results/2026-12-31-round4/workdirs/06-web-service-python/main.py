import json
import re
import signal
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

NOT_FOUND = (404, {"error": "not found"})
BAD_REQUEST = (400, {"error": "bad request"})


def sum_numbers(raw):
    try:
        numbers = json.loads(raw)["numbers"]
        # type() rather than isinstance(): true/false are not integers here.
        if not isinstance(numbers, list) or any(type(n) is not int for n in numbers):
            return BAD_REQUEST
    except (ValueError, KeyError, TypeError, RecursionError):
        return BAD_REQUEST
    return 200, {"sum": sum(numbers)}


class Handler(BaseHTTPRequestHandler):
    items = {}

    def __getattr__(self, name):
        # The base class looks up do_<METHOD>; route every method through one place.
        if name.startswith("do_"):
            return self.handle_any
        raise AttributeError(name)

    def handle_any(self):
        self.reply(*self.route())

    def route(self):
        if self.command == "GET":
            if self.path == "/health":
                return 200, {"status": "ok"}
            match = re.fullmatch(r"/items/(-?[0-9]+)", self.path)
            if match and match[1] in self.items:
                return 200, self.items[match[1]]
        elif self.command == "POST" and self.path == "/sum":
            try:
                length = int(self.headers.get("Content-Length", 0))
            except ValueError:
                return BAD_REQUEST
            if length < 0:
                return BAD_REQUEST
            return sum_numbers(self.rfile.read(length))
        return NOT_FOUND

    def reply(self, status, body):
        data = (json.dumps(body) + "\n").encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    def send_error(self, code, message=None, explain=None):
        # Keeps the base class's protocol errors in JSON instead of HTML.
        self.reply(code, {"error": message or "bad request"})

    def log_message(self, format, *args):
        pass


def stop(signum, frame):
    sys.exit(0)


def main():
    if len(sys.argv) != 3 or sys.argv[1] != "serve":
        sys.exit("usage: main.py serve PORT")
    with open("items.json", encoding="utf-8") as f:
        Handler.items = {str(item["id"]): item for item in json.load(f)}
    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    with ThreadingHTTPServer(("127.0.0.1", int(sys.argv[2])), Handler) as server:
        server.serve_forever()


if __name__ == "__main__":
    main()
