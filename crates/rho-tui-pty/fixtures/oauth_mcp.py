# A loopback MCP server that is its own OAuth authorization server, shaped
# as hosted MCP servers publish theirs, for rho's sign-in tests: the MCP
# endpoint answers 401 without its access token, naming its protected
# resource metadata, and `/authorize` approves at once, as a person
# clicking Allow, redirecting with the code, the state and the issuer.
# Its metadata lists scopes the 401 names none of. Prints its port, and
# appends each registration and each authorization request's query, as a
# JSON line, to the file it is given.
import json, sys, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
TOKEN = "fake-access-token"
record = sys.argv[1]
def note(kind, value):
    with open(record, "a") as f:
        f.write(json.dumps({"kind": kind, "value": value}) + "\n")
class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass
    def reply(self, status, body, headers=()):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        for name, value in headers:
            self.send_header(name, value)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    def do_GET(self):
        path, _, query = self.path.partition("?")
        origin = "http://127.0.0.1:%d" % self.server.server_port
        if path.startswith("/.well-known/oauth-protected-resource"):
            self.reply(200, {"resource": origin + "/mcp", "authorization_servers": [origin],
                             "scopes_supported": ["memory", "files", "gmail", "stripe"]})
        elif path == "/.well-known/oauth-authorization-server":
            self.reply(200, {"issuer": origin, "authorization_endpoint": origin + "/authorize",
                             "token_endpoint": origin + "/token",
                             "registration_endpoint": origin + "/register",
                             "scopes_supported": ["memory", "files", "gmail", "stripe"],
                             "response_types_supported": ["code"],
                             "code_challenge_methods_supported": ["S256"],
                             "token_endpoint_auth_methods_supported": ["none"],
                             "authorization_response_iss_parameter_supported": True})
        elif path == "/authorize":
            params = dict(urllib.parse.parse_qsl(query))
            note("authorize", params)
            back = params["redirect_uri"] + "?" + urllib.parse.urlencode(
                {"code": "granted-code", "state": params["state"], "iss": origin})
            self.send_response(302)
            self.send_header("location", back)
            self.send_header("content-length", "0")
            self.end_headers()
        else:
            self.reply(404, {})
    def do_POST(self):
        path = self.path.partition("?")[0]
        body = self.rfile.read(int(self.headers.get("content-length") or 0)).decode()
        origin = "http://127.0.0.1:%d" % self.server.server_port
        if path == "/register":
            registration = json.loads(body)
            note("register", registration)
            self.reply(201, dict(registration, client_id="fake-client"))
        elif path == "/token":
            self.reply(200, {"access_token": TOKEN, "token_type": "Bearer", "expires_in": 3600,
                             "refresh_token": "fake-refresh"})
        elif path == "/mcp" and self.headers.get("authorization") != "Bearer " + TOKEN:
            self.reply(401, {"error": "invalid_token"}, [("www-authenticate",
                'Bearer error="invalid_token", resource_metadata="%s/.well-known/oauth-protected-resource/mcp"' % origin)])
        elif path == "/mcp":
            message = json.loads(body)
            if "id" not in message:
                self.send_response(202)
                self.send_header("content-length", "0")
                self.end_headers()
                return
            method = message.get("method")
            if method == "initialize":
                result = {"protocolVersion": message["params"]["protocolVersion"],
                          "capabilities": {"tools": {}}, "serverInfo": {"name": "fake", "version": "1"}}
            elif method == "tools/list":
                result = {"tools": [{"name": "remember", "inputSchema": {"type": "object"}}]}
            else:
                result = {}
            self.reply(200, {"jsonrpc": "2.0", "id": message["id"], "result": result})
        else:
            self.reply(404, {})
    def do_DELETE(self):
        self.send_response(200)
        self.send_header("content-length", "0")
        self.end_headers()
server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print(server.server_port, flush=True)
server.serve_forever()
