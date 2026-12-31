import json
import re
import signal
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

NOT_FOUND = (404, {"error": "not found"})
BAD_REQUEST = (400, {"error": "bad request"})


def reject_constant(name):
    # NaN and Infinity are accepted by Python but are not valid JSON.
    raise ValueError(name)


def sum_numbers(body):
    try:
        data = json.loads(body, parse_constant=reject_constant)
    except (ValueError, RecursionError):
        return BAD_REQUEST
    numbers = data.get("numbers") if isinstance(data, dict) else None
    # type() rather than isinstance(): true and false are not integers here.
    if not isinstance(numbers, list) or any(type(n) is not int for n in numbers):
        return BAD_REQUEST
    return 200, {"sum": sum(numbers)}


class Handler(BaseHTTPRequestHandler):
    def __getattr__(self, name):
        # Route every method, including unknown ones, through handle_request.
        if name.startswith("do_"):
            return self.handle_request
        raise AttributeError(name)

    def handle_request(self):
        try:
            length = max(int(self.headers.get("Content-Length", 0)), 0)
        except ValueError:
            length = 0
        # Always consume the body so closing the connection does not reset it.
        body = self.rfile.read(length)
        path = self.path.split("?", 1)[0]

        status, payload = NOT_FOUND
        if self.command == "GET" and path == "/health":
            status, payload = 200, {"status": "ok"}
        elif self.command == "GET" and (match := re.fullmatch(r"/items/(-?[0-9]+)", path)):
            item_id = int(match[1])
            if item_id in self.server.items:
                status, payload = 200, self.server.items[item_id]
        elif self.command == "POST" and path == "/sum":
            status, payload = sum_numbers(body)

        data = (json.dumps(payload) + "\n").encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    def log_message(self, format, *args):
        pass


class Server(ThreadingHTTPServer):
    request_queue_size = 128


def main():
    if len(sys.argv) != 3 or sys.argv[1] != "serve":
        sys.exit("usage: main.py serve PORT")
    # Integers of any size are valid input and output.
    if hasattr(sys, "set_int_max_str_digits"):
        sys.set_int_max_str_digits(0)
    with open("items.json", encoding="utf-8") as f:
        items = {item["id"]: item for item in json.load(f)}

    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    with Server(("127.0.0.1", int(sys.argv[2])), Handler) as server:
        server.items = items
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass


if __name__ == "__main__":
    main()
