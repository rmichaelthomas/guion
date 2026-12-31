"""Serve the sample API: python3 public/serve.py public/public1  (prints the base URL; Ctrl-C to stop)."""

import http.server
import json
import sys
import urllib.parse
from pathlib import Path

data = json.loads(Path(sys.argv[1], "server", "items.json").read_text(encoding="utf-8"))
size, items = data["page_size"], data["items"]


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        url = urllib.parse.urlsplit(self.path)
        page = int(urllib.parse.parse_qs(url.query).get("page", ["1"])[0])
        body = {"items": items[(page - 1) * size : page * size], "next_page": page + 1 if page * size < len(items) else None}
        raw = json.dumps(body).encode()
        self.send_response(200 if url.path == "/items" else 404)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)


server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
print(f"http://127.0.0.1:{server.server_address[1]}", flush=True)
server.serve_forever()
