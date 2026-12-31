#!/usr/bin/env bash
# End-to-end package/API smoke test for an installed RsPanel instance.
# Used by CI after installing the .deb; can also be run manually on a test host.
#
# Environment:
#   RSPANEL_BASE_URL           default http://127.0.0.1:7080
#   RSPANEL_SMOKE_USER         default admin
#   RSPANEL_SMOKE_PASSWORD     default SmokePass!234
#   RSPANEL_SMOKE_SKIP_AGENT_RPC=1  skip direct root UDS RPC check
# The server must allow local file:// app sources for the CI store sync test:
#   RSPANEL_APPSTORE_ALLOW_LOCAL=1
set -euo pipefail

BASE_URL="${RSPANEL_BASE_URL:-http://127.0.0.1:7080}"
SCRIPT_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export RSPANEL_SMOKE_EXAMPLE_PLUGIN="${RSPANEL_SMOKE_EXAMPLE_PLUGIN:-$SCRIPT_ROOT/examples/plugins/hello/dist/com.example.hello-1.0.0.rspanel-plugin}"
echo "smoke: base=$BASE_URL"

if [ -d /var/www/rspanel-acme ] && [ "$(stat -c '%a %U:%G' /var/www/rspanel-acme)" != "755 root:root" ]; then
  echo "smoke: unexpected mode/owner on /var/www/rspanel-acme" >&2
  stat -c '%a %U:%G' /var/www/rspanel-acme >&2
  exit 1
fi
if [ -d /var/lib/rspanel/agent/acme ] && [ "$(stat -c '%a %U:%G' /var/lib/rspanel/agent/acme)" != "700 root:root" ]; then
  echo "smoke: unexpected mode/owner on /var/lib/rspanel/agent/acme" >&2
  stat -c '%a %U:%G' /var/lib/rspanel/agent/acme >&2
  exit 1
fi
if command -v dpkg >/dev/null 2>&1 && dpkg -s rspanel >/dev/null 2>&1; then
  dpkg -s rspanel | grep -Eq '(^Depends:|openssl).*curl|curl.*openssl' || {
    echo "smoke: rspanel package dependencies must include openssl and curl" >&2
    exit 1
  }
fi

python3 - "$BASE_URL" <<'PY'
import base64
import hashlib
import http.client
import json
import os
import stat
import subprocess
import sys
import time
import urllib.parse
import uuid

BASE = sys.argv[1].rstrip("/")
USER = os.environ.get("RSPANEL_SMOKE_USER", "admin")
PASSWORD = os.environ.get("RSPANEL_SMOKE_PASSWORD", "SmokePass!234")
parsed = urllib.parse.urlparse(BASE)
host = parsed.hostname or "127.0.0.1"
port = parsed.port or (443 if parsed.scheme == "https" else 80)
base_path = parsed.path.rstrip("/")


def raw_request(method, path, body=None, headers=None):
    conn = http.client.HTTPConnection(host, port, timeout=60)
    hdrs = {"Accept": "application/json"}
    if headers:
        hdrs.update(headers)
    data = None
    if body is not None:
        data = body.encode() if isinstance(body, str) else body
        hdrs.setdefault("Content-Type", "application/json")
    conn.request(method, base_path + path, body=data, headers=hdrs)
    resp = conn.getresponse()
    raw = resp.read()
    resp_headers = {k.lower(): v for k, v in resp.getheaders()}
    cookies = resp.headers.get_all("Set-Cookie") or []
    conn.close()
    return resp.status, resp_headers, raw, cookies


def wait_health():
    for _ in range(120):
        try:
            status, _, raw, _ = raw_request("GET", "/healthz")
            if status == 200 and json.loads(raw).get("status") == "ok":
                return
        except Exception:
            pass
        time.sleep(0.5)
    raise RuntimeError("server healthz did not become ready")


def run_root(args, input_text=None):
    cmd = args if os.geteuid() == 0 else ["sudo", "-n"] + args
    return subprocess.run(
        cmd, input=input_text, text=True, capture_output=True, check=True
    )


class Client:
    def __init__(self):
        self.cookie = ""
        self.csrf = ""

    def set_session(self, cookies, body):
        if cookies:
            self.cookie = cookies[0].split(";", 1)[0]
        self.csrf = body.get("csrf_token", "")

    def request(self, method, path, body=None, expect=None, auth=True):
        headers = {}
        if auth and self.cookie:
            headers["Cookie"] = self.cookie
        if method not in ("GET", "HEAD") and auth and self.csrf:
            headers["X-Rspanel-CSRF"] = self.csrf
        payload = None
        if body is not None:
            payload = json.dumps(body)
        status, resp_headers, raw, cookies = raw_request(
            method, path, payload, headers
        )
        text = raw.decode("utf-8", "replace")
        try:
            data = json.loads(text) if text else None
        except json.JSONDecodeError:
            data = text
        if expect is not None:
            allowed = expect if isinstance(expect, (tuple, list, set)) else (expect,)
            if status not in allowed:
                raise AssertionError(
                    f"{method} {path}: expected {allowed}, got {status}: {text[:500]}"
                )
        return status, resp_headers, data, cookies, text

    def wait_job(self, job_id, timeout=120):
        deadline = time.time() + timeout
        last = None
        while time.time() < deadline:
            status, _, data, _, text = self.request("GET", f"/api/v1/jobs/{job_id}")
            assert status == 200, text
            last = data
            st = data.get("status")
            if st in ("succeeded", "failed", "cancelled"):
                return data
            time.sleep(0.5)
        raise RuntimeError(f"job {job_id} did not finish in {timeout}s: {last}")


def sha(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def build_store_repo():
    # /tmp is private to rspanel-server (PrivateTmp=true) and /home is hidden
    # by ProtectHome=true, so use a world-traversable location outside /tmp.
    base = "/srv"
    run_root(["mkdir", "-p", base])
    repo = os.path.join(base, f"rspanel-smoke-store-{uuid.uuid4().hex}")
    if os.geteuid() == 0:
        os.makedirs(repo, mode=0o700)
    else:
        run_root(["mkdir", "-m", "700", repo])
        run_root(["chown", "-R", f"{os.getuid()}:{os.getgid()}", repo])
    vdir = os.path.join(repo, "templates", "demo", "1.0.0")
    os.makedirs(vdir, exist_ok=True)
    manifest = (
        "schema_version: 1\n"
        "id: demo\n"
        "name: Smoke Demo\n"
        "version: 1.0.0\n"
        "summary: Smoke test template\n"
        "categories: [tools]\n"
        'min_rspanel_version: "0.1.0"\n'
        "variables:\n"
        "  - key: port\n"
        "    label: Port\n"
        "    type: port\n"
        "    default: 18080\n"
        "    required: true\n"
        "  - key: password\n"
        "    label: Password\n"
        "    type: secret\n"
        "    required: true\n"
        "    generate: true\n"
        "    min_length: 12\n"
        "compose:\n"
        "  template: compose.yaml.tmpl\n"
        "  primary_service: web\n"
    )
    compose = (
        "services:\n"
        "  web:\n"
        "    image: busybox:1.36\n"
        "    command: [\"sh\", \"-c\", \"sleep 60\"]\n"
        "    ports:\n"
        "      - \"{{ port }}:80\"\n"
        "    environment:\n"
        "      APP_PASSWORD: \"{{ password }}\"\n"
    )
    manifest_b = manifest.encode()
    compose_b = compose.encode()
    with open(os.path.join(vdir, "manifest.yaml"), "wb") as f:
        f.write(manifest_b)
    with open(os.path.join(vdir, "compose.yaml.tmpl"), "wb") as f:
        f.write(compose_b)
    index = {
        "schema_version": 1,
        "store_id": "smoke-store",
        "generated_at": "2026-12-30T00:00:00Z",
        "apps": [
            {
                "id": "demo",
                "name": "Smoke Demo",
                "summary": "Smoke test template",
                "categories": ["tools"],
                "latest_version": "1.0.0",
                "versions": [
                    {
                        "version": "1.0.0",
                        "min_rspanel_version": "0.1.0",
                        "manifest": "templates/demo/1.0.0/manifest.yaml",
                        "compose_template": "templates/demo/1.0.0/compose.yaml.tmpl",
                        "files": {
                            "manifest.yaml": sha(manifest_b),
                            "compose.yaml.tmpl": sha(compose_b),
                        },
                        "manifest_sha256": sha(manifest_b),
                        "compose_sha256": sha(compose_b),
                        "deprecated": False,
                    }
                ],
            }
        ],
    }
    with open(os.path.join(repo, "index.json"), "w") as f:
        json.dump(index, f, indent=2)
    with open(os.path.join(repo, "rspanel-store.yaml"), "w") as f:
        f.write(
            "schema_version: 1\n"
            "store_id: smoke-store\n"
            "name: Smoke Store\n"
            "index: index.json\n"
            "categories: [tools]\n"
        )
    for args in (
        ["git", "init", "-q", "-b", "main"],
        ["git", "add", "-A"],
        [
            "git",
            "-c",
            "user.name=Smoke",
            "-c",
            "user.email=smoke@example.test",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    ):
        subprocess.run(args, cwd=repo, check=True)
    # The server runs as the unprivileged rspanel user and must be able to
    # clone/read the temporary source (also avoids git safe.directory refusal).
    run_root(["chown", "-R", "rspanel:rspanel", repo])
    return repo


wait_health()
c = Client()
status, _, auth_status, _, text = c.request("GET", "/api/v1/auth/status", auth=False)
assert status == 200 and isinstance(auth_status, dict), text
if not auth_status.get("initialized"):
    run_root(["rspanel-ctl", "--config", "/etc/rspanel/server.toml", "setup-token"])
    token_raw = run_root(
        ["cat", "/var/lib/rspanel/server/setup-token.json"]
    ).stdout
    token = json.loads(token_raw)["token"]
    status, _, body, cookies, text = c.request(
        "POST",
        "/api/v1/auth/setup",
        {"token": token, "username": USER, "password": PASSWORD},
        expect=(200, 201),
        auth=False,
    )
else:
    status, _, body, cookies, text = c.request(
        "POST",
        "/api/v1/auth/login",
        {"username": USER, "password": PASSWORD},
        expect=200,
        auth=False,
    )
assert isinstance(body, dict) and body.get("csrf_token"), text
c.set_session(cookies, body)
print("smoke: authenticated")

# Core read paths (server + agent).
c.request("GET", "/readyz", expect=200)
status, _, me, _, _ = c.request("GET", "/api/v1/auth/me", expect=200)
assert me.get("username") == USER or me.get("user", {}).get("username") == USER, me
status, _, overview, _, _ = c.request("GET", "/api/v1/hosts/local/overview", expect=200)
assert overview.get("host_id") == "local", overview
status, _, docker, _, _ = c.request("GET", "/api/v1/containers/status", expect=200)
assert docker.get("host_id") == "local" and "compose_available" in docker, docker
dc = c.request("GET", "/api/v1/containers/daemon-config", expect=200)[2]
assert "config" in dc and "docker_installed" in dc, dc
nets = c.request("GET", "/api/v1/networks", expect=200)[2]
assert isinstance(nets.get("items"), list), nets
vols = c.request("GET", "/api/v1/volumes", expect=200)[2]
assert isinstance(vols.get("items"), list), vols
c.request("DELETE", "/api/v1/containers/smoke-no-such", expect=400)
c.request("POST", "/api/v1/images/prune", {"confirm": False}, expect=400)
c.request("POST", "/api/v1/images/pull", {"image": "bad image"}, expect=400)
print("smoke: container resources validation ok")

# Host toolbox read paths + confirmation/validation guards (no destructive mutation in smoke).
tb = c.request("GET", "/api/v1/hosts/local/system/toolbox", expect=200)[2]
assert "timezone" in tb and "reboot_required" in tb and "journalctl_available" in tb, tb
c.request("POST", "/api/v1/hosts/local/system/timezone", {"timezone": "UTC"}, expect=400)
c.request(
    "POST",
    "/api/v1/hosts/local/system/journal/vacuum",
    {"days": 7},
    expect=400,
)
c.request(
    "POST",
    "/api/v1/hosts/local/system/docker/prune",
    {"kind": "containers"},
    expect=400,
)
updates = c.request("GET", "/api/v1/hosts/local/system/updates", expect=200)[2]
assert "manager" in updates and "count" in updates, updates
print("smoke: host toolbox validation ok")

# Plugin package inspect/install/enable/RPC/UI/uninstall.
plugin_path = os.environ.get("RSPANEL_SMOKE_EXAMPLE_PLUGIN", "")
assert plugin_path and os.path.isfile(plugin_path), f"example plugin package missing: {plugin_path}"
with open(plugin_path, "rb") as fh:
    plugin_b64 = base64.b64encode(fh.read()).decode()
inspect = c.request(
    "POST", "/api/v1/plugins/inspect", {"package_base64": plugin_b64}, expect=200
)[2]
assert inspect.get("manifest", {}).get("id") == "com.example.hello", inspect
c.request(
    "POST",
    "/api/v1/plugins/install",
    {"package_base64": plugin_b64, "granted_permissions": ["kv"]},
    expect=400,
)
installed = c.request(
    "POST",
    "/api/v1/plugins/install",
    {
        "package_base64": plugin_b64,
        "confirm_unsigned": True,
        "granted_permissions": [
            "kv",
            "log",
            "notify",
            "capability:host.metrics.read@all",
        ],
    },
    expect=201,
)[2]
assert installed.get("status") == "installed", installed
enabled = c.request(
    "POST", "/api/v1/plugins/com.example.hello/enable", expect=200
)[2]
assert enabled.get("status") == "enabled", enabled
ping = c.request(
    "POST",
    "/api/v1/plugins/com.example.hello/rpc",
    {"method": "ping"},
    expect=200,
)[2]
assert ping["payload"]["plugin"] == "com.example.hello", ping
kv_set = c.request(
    "POST",
    "/api/v1/plugins/com.example.hello/rpc",
    {"method": "kv.set", "payload": {"key": "smoke", "value": "ok"}},
    expect=200,
)[2]
assert kv_set["payload"]["data"]["saved"] is True, kv_set
kv_get = c.request(
    "POST",
    "/api/v1/plugins/com.example.hello/rpc",
    {"method": "kv.get", "payload": {"key": "smoke"}},
    expect=200,
)[2]
assert kv_get["payload"]["data"]["value"] == "ok", kv_get
metrics = c.request(
    "POST",
    "/api/v1/plugins/com.example.hello/rpc",
    {"method": "metrics", "host_id": "local"},
    expect=200,
)[2]
assert metrics["payload"]["ok"] is True, metrics
ticket = c.request(
    "POST", "/api/v1/plugins/com.example.hello/ui-ticket", expect=200
)[2]["ticket"]
status, hdrs, _, _, plugin_ui = c.request(
    "GET",
    f"/plugin-ui/com.example.hello/1.0.0/ui/index.html?ticket={urllib.parse.quote(ticket)}",
    auth=False,
    expect=200,
)
assert "Hello Plugin" in plugin_ui, plugin_ui[:200]
assert "frame-ancestors 'self'" in hdrs.get("content-security-policy", ""), hdrs
c.request("POST", "/api/v1/plugins/com.example.hello/disable", expect=200)
c.request(
    "DELETE", "/api/v1/plugins/com.example.hello?confirm=true", expect=204
)
print("smoke: plugin inspect/install/rpc/ui/uninstall ok")
status, _, sources, _, _ = c.request("GET", "/api/v1/app-store/sources", expect=200)
official = [s for s in sources.get("items", []) if s.get("kind") == "official"]
assert official, sources
assert official[0]["trust_mode"] == "pinned_key" and official[0]["pinned_fingerprint"], official[0]
status, _, stacks, _, _ = c.request("GET", "/api/v1/app-stacks", expect=200)
assert isinstance(stacks.get("items"), list), stacks
db_data = c.request("GET", "/api/v1/database-instances?host_id=local", expect=200)[2]
assert isinstance(db_data.get("engines"), list) and isinstance(db_data.get("items"), list), db_data
bad_db = c.request(
    "POST",
    "/api/v1/database-instances/install",
    {"engine": "sqlite"},
    expect=400,
)[2]
assert bad_db.get("code") == "invalid_argument", bad_db
bad_adopt = c.request(
    "POST",
    "/api/v1/database-instances/adopt",
    {
        "engine": "mysql",
        "port": 3306,
        "listen_host": "127.0.0.1",
        "admin_user": "root",
        "admin_password": "x",
    },
    expect=400,
)[2]
assert bad_adopt.get("code") == "invalid_argument", bad_adopt
print("smoke: core API and agent checks ok")

# App store local source sync + catalog.
repo = build_store_repo()
secret_value = "SmokeSecret!234567"
status, _, created, _, text = c.request(
    "POST",
    "/api/v1/app-store/sources",
    {
        "name": "smoke-local",
        "url": "file://" + repo,
        "ref": "main",
        "trust_mode": "allow_unsigned",
    },
    expect=201,
)
source_id = created["id"]
status, _, sync_job, _, _ = c.request(
    "POST", f"/api/v1/app-store/sources/{source_id}/sync", expect=202
)
job = c.wait_job(sync_job["id"])
assert job["status"] == "succeeded", job
status, _, catalog, _, _ = c.request(
    "GET", f"/api/v1/app-store/catalog?source_id={source_id}", expect=200
)
items = catalog.get("items", [])
assert len(items) == 1 and items[0]["id"] == "demo", catalog
assert items[0]["signature_status"] == "unsigned", items[0]
status, _, detail, _, _ = c.request(
    "GET", f"/api/v1/app-store/catalog/{source_id}/demo", expect=200
)
assert detail["versions"][0]["manifest"]["variables"][0]["key"] == "port", detail
print("smoke: app store sync and catalog ok")

# Install app (secret must never leak into Job/API/audit), then uninstall.
status, _, install_job, _, text = c.request(
    "POST",
    "/api/v1/app-store/install",
    {
        "host_id": "local",
        "source_id": source_id,
        "app_id": "demo",
        "version": "1.0.0",
        "name": "smoke-demo",
        "variables": {"port": 18099, "password": secret_value},
    },
    expect=202,
)
assert secret_value not in text
ijob = c.wait_job(install_job["id"])
assert ijob["status"] in ("succeeded", "failed"), ijob
assert secret_value not in json.dumps(ijob), ijob
status, _, stacks, _, text = c.request("GET", "/api/v1/app-stacks", expect=200)
assert secret_value not in text
demo = [s for s in stacks["items"] if s["name"] == "smoke-demo"]
assert len(demo) == 1, stacks
demo = demo[0]
assert demo["source"] == "template" and demo["app_template_version"] == "1.0.0", demo
assert "work_dir" not in (demo.get("observed") or {}), demo
var_map = {v["key"]: v for v in demo["variables"]}
assert var_map["password"]["secret"] is True and var_map["password"]["value"] is None, demo
if ijob["status"] == "failed":
    print("smoke: app install failed cleanly (no usable docker compose):", ijob.get("message"))
else:
    print("smoke: app install succeeded")
status, _, _, _, _ = c.request("DELETE", f"/api/v1/app-stacks/{demo['id']}", expect=204)
print("smoke: app install/uninstall ok")

# Custom Compose validation + deploy + delete.
status, _, bad, _, _ = c.request(
    "POST",
    "/api/v1/app-stacks",
    {
        "host_id": "local",
        "name": "smoke-bad",
        "compose_yaml": "services:\n  web:\n    image: busybox:1.36\n    privileged: true\n",
    },
    expect=422,
)
assert bad.get("code") == "validation_failed", bad
status, _, custom_job, _, _ = c.request(
    "POST",
    "/api/v1/app-stacks",
    {
        "host_id": "local",
        "name": "smoke-custom",
        "compose_yaml": "services:\n  web:\n    image: busybox:1.36\n    command: [\"sleep\", \"30\"]\n",
    },
    expect=202,
)
cjob = c.wait_job(custom_job["id"])
assert cjob["status"] in ("succeeded", "failed"), cjob
status, _, stacks, _, _ = c.request("GET", "/api/v1/app-stacks", expect=200)
custom = [s for s in stacks["items"] if s["name"] == "smoke-custom"]
assert len(custom) == 1 and custom[0]["source"] == "custom", stacks
status, _, _, _, _ = c.request("DELETE", f"/api/v1/app-stacks/{custom[0]['id']}", expect=204)
print("smoke: custom Compose stack validation/lifecycle ok")

# ACME request validation.
status, _, bad, _, _ = c.request(
    "POST",
    "/api/v1/certificates/acme",
    {"host_id": "local", "domains": ["*.example.test"], "email": "admin@example.test"},
    expect=400,
)
status, _, bad, _, _ = c.request(
    "POST",
    "/api/v1/certificates/acme",
    {"host_id": "local", "domains": ["example.test"], "email": "bad"},
    expect=400,
)
status, _, bad, _, _ = c.request(
    "POST",
    "/api/v1/certificates/acme",
    {
        "host_id": "local",
        "domains": ["example.test"],
        "email": "admin@example.test",
        "directory_url": "http://127.0.0.1:9/directory",
    },
    expect=400,
)
if os.environ.get("RSPANEL_SMOKE_SKIP_AGENT_RPC") != "1":
    rpc_in = {
        "jsonrpc": "2.0",
        "id": "smoke-acme",
        "method": "sites.cert_issue",
        "params": {
            "cert_id": "smokeacme",
            "domains": ["example.test"],
            "email": "admin@example.test",
            "directory_url": "http://127.0.0.1:9/directory",
        },
    }
    rpc_resp = run_root(
        [
            "curl",
            "-sS",
            "--unix-socket",
            "/run/rspanel/agent.sock",
            "-H",
            "Content-Type: application/json",
            "-d",
            json.dumps(rpc_in),
            "http://localhost/rpc/v1",
        ]
    ).stdout
    rpc = json.loads(rpc_resp)
    assert rpc.get("error") and rpc["error"]["data"]["code"] == "acme_failed", rpc
    assert "https" in rpc["error"]["message"], rpc
print("smoke: ACME validation and agent RPC ok")

# Audit trail must not contain plaintext secrets.
status, _, audits, _, text = c.request("GET", "/api/v1/audit-logs?limit=200", expect=200)
assert secret_value not in text
actions = {i.get("action") for i in audits.get("items", [])}
for expected in ("apps.install", "apps.uninstall", "stacks.apply", "stacks.remove", "plugins.install", "plugins.enable", "plugins.rpc", "plugins.capability_call", "plugins.uninstall"):
    assert expected in actions, f"missing audit action {expected}: {sorted(actions)}"
run_root(["rm", "-rf", repo])
print("smoke: audit checks ok")
print("smoke: ALL OK")
PY
