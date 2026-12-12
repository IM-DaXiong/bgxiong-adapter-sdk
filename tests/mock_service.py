#!/usr/bin/env python3
"""Minimal mock author service for examples/dynamic-text-catalog."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json

ENGINES = {
    "rev": "mock-1",
    "expire": "9999-12-31T00:00:00Z",
    "engines": [
        {"engine_id": "alpha-fast", "title": "Alpha Fast", "params": {"max": 1024}},
        {"engine_id": "beta-think", "title": "Beta Think", "params": {"max": 4096}},
    ],
}


class Handler(BaseHTTPRequestHandler):
    def _json(self, code, body):
        raw = json.dumps(body).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self):
        if self.path.startswith("/engines"):
            self._json(200, ENGINES)
        else:
            self._json(404, {"error": "not found"})

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        raw = self.rfile.read(length) if length else b"{}"
        try:
            data = json.loads(raw.decode("utf-8"))
        except Exception:
            data = {}
        if self.path.startswith("/reply"):
            engine = data.get("engine", "?")
            prompt = json.dumps(data.get("prompt", {}), ensure_ascii=False)
            self._json(200, {"text": f"[{engine}] echo: {prompt[:200]}"})
        else:
            self._json(404, {"error": "not found"})

    def log_message(self, fmt, *args):
        print("[mock]", fmt % args)


if __name__ == "__main__":
    host, port = "127.0.0.1", 8765
    print(f"dynamic-text-catalog mock on http://{host}:{port}")
    HTTPServer((host, port), Handler).serve_forever()
