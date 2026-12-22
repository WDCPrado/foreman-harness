"""Servidor temporal del panel. Foreman lo inicia junto a agent_panel.py."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import secrets
import sys
import time


class Panel(BaseHTTPRequestHandler):
    timeout = 4

    def log_message(self, *args):
        pass

    def reply(self, status, content):
        page = isinstance(content, bytes)
        body = content if page else json.dumps(content).encode()
        self.send_response(status)
        self.send_header("Content-Type", ("text/html" if page else "application/json") + "; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'self' https://linear.app https://*.linear.app; base-uri 'none'; form-action 'none'")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.headers.get("Host") != host or self.headers.get("Origin", origin) != origin:
            return self.reply(403, {})
        if self.path == "/" and self.command == "GET":
            return self.reply(200, page)
        if self.path != "/api/agents":
            return self.reply(404, {})
        auth = self.headers.get("Authorization", "").encode()
        if not secrets.compare_digest(auth, ("Bearer " + token).encode()):
            return self.reply(401, {"error": "Abre un panel nuevo con /agentes."})
        try:
            if self.command == "GET":
                return self.reply(200, snapshot(home, roles, models))
            if self.headers.get("Origin") != origin or self.headers.get_content_type() != "application/json":
                return self.reply(403, {})
            length = int(self.headers.get("Content-Length", "0"))
            if not 0 < length <= 4096 or "Transfer-Encoding" in self.headers:
                return self.reply(400, {})
            change = json.loads(self.rfile.read(length))
            return self.reply(200, update(home, roles, models, change))
        except (ValueError, PermissionError, RecursionError):
            return self.reply(409, {"error": "Revisa los valores o vuelve a abrir el panel. La configuración pudo cambiar en otra sesión."})

    do_POST = do_GET


if __name__ == "__main__":
    config = json.load(sys.stdin)
    page = config["html"].encode()
    home, roles, models = Path.home(), config["roles"], config["models"]
    token = secrets.token_urlsafe(32)
    with HTTPServer(("127.0.0.1", 0), Panel) as server:
        host = f"127.0.0.1:{server.server_port}"
        origin = "http://" + host
        # El fragmento nunca se envía al servidor en la URL.
        print(f"{origin}/#{token}", flush=True)
        server.timeout = 2
        deadline = time.monotonic() + 1800
        while time.monotonic() < deadline:
            server.handle_request()
