import json
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

with open("items.json", encoding="utf-8") as handle:
    ITEMS = {str(item["id"]): item for item in json.load(handle)}


class Handler(BaseHTTPRequestHandler):
    def reply(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == "/health":
            return self.reply(200, {"status": "ok"})
        if self.path.startswith("/items/"):
            item = ITEMS.get(self.path[len("/items/"):])
            if item is not None:
                return self.reply(200, item)
        return self.reply(404, {"error": "not found"})

    def do_POST(self):
        if self.path != "/sum":
            return self.reply(404, {"error": "not found"})
        raw = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        try:
            numbers = json.loads(raw)["numbers"]
            if not isinstance(numbers, list) or any(type(n) is not int for n in numbers):
                raise ValueError
        except (ValueError, KeyError, TypeError):
            return self.reply(400, {"error": "bad request"})
        return self.reply(200, {"sum": sum(numbers)})

    def log_message(self, *args):
        pass


HTTPServer(("127.0.0.1", int(sys.argv[2])), Handler).serve_forever()
