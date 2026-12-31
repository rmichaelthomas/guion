"""Item service: python3 main.py serve PORT"""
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
    except (ValueError, KeyError, TypeError, RecursionError):
        return BAD_REQUEST
    # type() rather than isinstance(): JSON true/false must not count as integers.
    if not isinstance(numbers, list) or any(type(n) is not int for n in numbers):
        return BAD_REQUEST
    return 200, {"sum": sum(numbers)}


def make_handler(items):
    class Handler(BaseHTTPRequestHandler):
        def __getattr__(self, name):
            # The base class looks up do_<METHOD>; route every method to one place.
            if name.startswith("do_"):
                return self.respond
            raise AttributeError(name)

        def respond(self):
            path = self.path.split("?", 1)[0]
            item = re.fullmatch(r"/items/(-?[0-9]+)", path)
            status, body = NOT_FOUND
            if self.command == "GET" and path == "/health":
                status, body = 200, {"status": "ok"}
            elif self.command == "GET" and item:
                found = items.get(int(item[1]))
                if found is not None:
                    status, body = 200, found
            elif self.command == "POST" and path == "/sum":
                try:
                    length = int(self.headers.get("Content-Length", 0))
                    if length < 0:
                        raise ValueError
                except ValueError:
                    status, body = BAD_REQUEST
                else:
                    status, body = sum_numbers(self.rfile.read(length))
            self.reply(status, body)

        def reply(self, status, body):
            data = (json.dumps(body) + "\n").encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(data)

        def log_message(self, format, *args):
            pass

    return Handler


def main():
    if len(sys.argv) != 3 or sys.argv[1] != "serve":
        sys.exit("usage: main.py serve PORT")
    sys.set_int_max_str_digits(0)  # integers of any size are valid input
    with open("items.json", encoding="utf-8") as f:
        items = {item["id"]: item for item in json.load(f)}
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    with ThreadingHTTPServer(("127.0.0.1", int(sys.argv[2])), make_handler(items)) as server:
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass


if __name__ == "__main__":
    main()
