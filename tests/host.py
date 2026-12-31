"""仅在 host.sh 启动的无外网测试容器内运行，使用临时数据库和模拟上游。"""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import hashlib
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
import re
from pathlib import Path
import secrets
import socket
import socketserver
import statistics
import subprocess
import threading
import time

PATH = "/v1/accounts/weekly-quota"
FAST_PATH = "/v1/account-groups/fast-mode"
ADMIN = secrets.token_hex(24)
TOKEN = "wq_" + secrets.token_hex(32)
COOKIE = ""


def sql(statement):
    result = subprocess.run(
        ["/tools/psql", "-XqAt", "-v", "ON_ERROR_STOP=1", "-h", "127.0.0.1", "-U", "postgres"],
        input=statement,
        text=True,
        capture_output=True,
        env={"LD_LIBRARY_PATH": "/tools"},
    )
    if result.returncode:
        raise RuntimeError(result.stderr.splitlines()[0])
    return result.stdout.strip()


def request(path, status, token=None, *, cookie="", data=None, method=None):
    headers = {}
    if cookie:
        headers["Cookie"] = cookie
    if token is not None:
        headers["Authorization"] = "Bearer " + token
    if isinstance(data, bytes):
        headers["Content-Type"] = "application/gzip"
    elif data is not None:
        data = json.dumps(data).encode()
        headers["Content-Type"] = "application/json"
    with closing(http.client.HTTPConnection("127.0.0.1", 8080, timeout=10)) as conn:
        conn.request(method or ("GET" if data is None else "POST"), path, data, headers)
        response = conn.getresponse()
        body = response.read()
    assert response.status == status, (path, status, response.status)
    return response.headers, body


def admin(path, data=None, status=200):
    _, body = request("/api/admin/" + path, status, cookie=COOKIE, data=data)
    return json.loads(body)["data"]


def bootstrap():
    global COOKIE
    for _ in range(200):
        if host.poll() is not None:
            raise RuntimeError("host exited during startup")
        try:
            request("/api/auth/status", 200)
            break
        except ConnectionError:
            time.sleep(0.1)
    headers, _ = request("/api/auth/login", 200, data={"mode": "admin", "password": ADMIN})
    COOKIE = next(v.split(";")[0] for v in headers.get_all("Set-Cookie") if v.startswith("cpr_session="))
    blob = Path("/plugin.tar.gz").read_bytes()
    digest = hashlib.sha256(blob).hexdigest()
    upload = "plugins/artifacts/upload"
    assert admin(upload + "/verify", blob)["metadata"]["sha256"] == digest
    installation = admin(upload + "?sha256=" + digest, blob, 201)
    assert installation["defaultInstanceId"] and not installation["configurationRequired"]
    print("verified and installed", digest)


def configure(token):
    (instance,) = admin("plugins/instances")
    assert instance["enabled"] and instance["running"] and not instance["compatibilityWarning"]
    (binding,) = instance["bindings"]
    assert binding["stage"] == "http" and binding["failurePolicy"] == "reject"
    assert instance["configuration"] == {}
    assert instance["runtime"]["actualRevision"] == instance["revision"]
    update = {k: instance[k] for k in ("name", "artifactSha256", "configuration", "bindings", "enabled")}
    update.update(expectedRevision=instance["revision"], secrets={"readToken": token})
    admin("plugins/instances/update", {"id": instance["id"], "instance": update})


def expected():
    def week(used, reset=1704672000000):
        return {"usedPercent": used, "resetAtMs": reset, "observedAtMs": 1704067200123}

    rows = [
        ("c1", "openai", "Sample+c1@example.invalid", "pro", week(18)),
        ("c2", "openai", None, None, week(0, None)),
        ("c3", "openai", "Sample+c3@example.invalid", "plus", None),
        ("g1", "xai", "Sample+g1@example.invalid", "supergrok", week(37.5)),
        ("g2", "xai", None, None, None),
    ]
    return {
        "accounts": [
            dict(
                id="acct_" + id,
                provider=provider,
                name="Sample " + id,
                email=email,
                plan=plan,
                enabled=id != "c3",
                credentialState="expired" if id == "c3" else "ready",
                limitReached=id == "c2",
                weekly=w,
            )
            for id, provider, email, plan, w in rows
        ]
    }


def check(token, want):
    start = time.perf_counter()
    headers, body = request(PATH, 200, token)
    elapsed = (time.perf_counter() - start) * 1000
    assert headers.get_content_type() == "application/json"
    assert headers["Cache-Control"] == "no-store"
    got = json.loads(body)
    assert list(got) == ["accounts"]
    assert len(got["accounts"]) == len(want["accounts"])
    for actual, row in zip(got["accounts"], want["accounts"]):
        assert actual.keys() == row.keys()
        for field, value in row.items():
            assert actual[field] == value, field
    return elapsed


def reset():
    sql("SELECT pg_stat_statements_reset()")
    Mock.requests = 0
    HTTPS.attempts = 0


def measure(label, timings, reads):
    rows = json.loads(
        sql("""
        select coalesce(json_agg(json_build_array(calls, lower(query))), '[]')
        from pg_stat_statements where query not like '%pg_stat_statements%'
    """)
    )
    lookups = sum(n for n, q in rows if "and quota_observed_at is not null" in q)
    tables = set()
    for _, query in rows:
        assert query.lstrip().startswith("select ")
        tables.update(re.findall(r"\b(?:from|join|into|update)\s+([\w.]+)", query))
    total = sum(n for n, _ in rows)
    print(
        f"{label} n={len(timings)} median={statistics.median(timings):.2f}ms max={max(timings):.2f}ms "
        f"SQL={total} quota={lookups} HTTP={Mock.requests} HTTPS={HTTPS.attempts}",
        sorted(tables),
    )
    # 所有 SQL 只允许读已知当前表，意外查询即失败，包括用量、预测和历史表
    assert tables <= {
        "provider_accounts",
        "outbound_proxies",
        "account_groups",
        "account_group_accounts",
        "runtime_settings",
    }
    assert Mock.requests == HTTPS.attempts == 0
    assert lookups == reads
    if not reads:
        assert total == 0


class HTTPS(socketserver.BaseRequestHandler):
    attempts = 0

    def handle(self):
        HTTPS.attempts += 1


class Mock(BaseHTTPRequestHandler):
    requests = 0
    models = 0

    def log_message(self, *args):
        pass

    def parse_request(self):
        Mock.requests += 1
        return super().parse_request()

    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        self.wfile.write(
            b'{"object":"list","data":[{"id":"gpt-5.4","object":"model","created":1704067200,"owned_by":"openai"}]}'
        )

    def do_POST(self):
        Mock.models += 1
        assert self.path.endswith("/responses")
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert data["model"] == "gpt-5.4"
        value = dict(
            id="resp_sample",
            object="response",
            model=data["model"],
            status="completed",
            created_at=int(time.time()),
            output=[],
            usage=dict(input_tokens=1, output_tokens=1, total_tokens=2),
        )
        self.send_response(200)
        if data.get("stream"):
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for seq, kind in enumerate(("response.created", "response.completed")):
                event = dict(sequence_number=seq, type=kind, response=value)
                self.wfile.write(f"event: {kind}\ndata: {json.dumps(event)}\n\n".encode())
        else:
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps(value).encode())


def denied(token=None, cookie=""):
    for path in (PATH, FAST_PATH):
        headers, body = request(path, 401, token, cookie=cookie)
        assert body == b"" and headers["WWW-Authenticate"] == "Bearer"


def isolation(token, key):
    denied()
    denied(key)
    denied(ADMIN)
    denied(cookie=COOKIE)
    denied("wq_" + secrets.token_hex(32))
    for path in (PATH, FAST_PATH):
        for method in ("POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"):
            headers, body = request(path, 405, token, method=method)
            assert headers["Allow"] == "GET" and body == b""


def other_paths(token):
    for path, encoded in (
        (PATH, PATH.replace("quota", "%71uota")),
        (FAST_PATH, FAST_PATH.replace("fast", "%66ast")),
    ):
        for variant in (path + "/", path + "/more", encoded):
            request(variant, 404, token)
        assert request(path.upper(), 200, token)[1] == Path("web/index.html").read_bytes()


def check_groups(token, want):
    start = time.perf_counter()
    headers, body = request(FAST_PATH, 200, token)
    elapsed = (time.perf_counter() - start) * 1000
    assert headers.get_content_type() == "application/json"
    assert headers["Cache-Control"] == "no-store"
    got = json.loads(body)
    assert list(got) == ["groups"]
    assert sorted(got["groups"], key=lambda g: g["id"]) == sorted(want, key=lambda g: g["id"])
    return elapsed


def fast_modes(token, key):
    # 保留初始分组，空库应返回空数组
    want = [
        {k: row[k] for k in ("id", "name", "enabled", "fastMode")}
        for row in admin("account-groups?pageSize=200")["items"]
    ]
    check_groups(token, want)
    fields = dict(name="主力组", description="仅管理端可见", color="#A855F780")
    group_id = admin("account-groups/create", fields, 201)["id"]
    group = dict(id=group_id, name=fields["name"], enabled=True, fastMode="default")
    want.append(group)
    check_groups(token, want)
    for mode in ("enabled", "disabled", "ultrafast"):
        admin("account-groups/update", dict(fields, id=group_id, fastMode=mode))
        group["fastMode"] = mode
        check_groups(token, want)

    # 直接准备整页空分组，再用真实的停用操作发布新配置，验证跨页结果和停用组原档位
    sql("""
        insert into account_groups(id, name, color, created_at, updated_at)
        select 'grp_' || lpad(to_hex(i), 32, '0'), 'Fixture ' || i, '#112233FF', now(), now()
        from generate_series(1, 200) as i
    """)
    want.extend(
        dict(id=f"grp_{i:032x}", name=f"Fixture {i}", enabled=True, fastMode="default") for i in range(1, 201)
    )
    admin("account-groups/disable", dict(id=group_id))
    group["enabled"] = False
    time.sleep(0.25)
    reset()
    check_groups(token, want)
    assert Mock.requests == HTTPS.attempts == 0
    reset()
    isolation(token, key)
    measure("group cache hit", [check_groups(token, want)], 0)


def inference(token, key):
    # 单独加入可路由的本地模型账号，不参与五账号测量
    sql("UPDATE provider_accounts SET enabled = false")
    local = dict(
        provider="openai",
        authentication_kind="api_key",
        name="Local",
        api_key=secrets.token_hex(24),
        transport="http",
        base_url="http://127.0.0.1:8090/v1",
    )
    admin("accounts/import", dict(provider="openai", data=local), 201)
    prompt = dict(
        model="gpt-5.4",
        stream=False,
        store=False,
        input=[dict(type="message", role="user", content=[dict(type="input_text", text="test")])],
    )
    before = Mock.models
    request("/v1/responses", 401, token, data=prompt)
    assert Mock.models == before
    # 目录写入数据库后，推理入口可能尚未加载该模型
    for _ in range(50):
        _, catalog = request("/v1/models", 200, key)
        if any(m["id"] == "gpt-5.4" for m in json.loads(catalog)["data"]):
            break
        time.sleep(0.05)
    else:
        raise RuntimeError("local model catalogue missing")
    _, body = request("/v1/responses", 200, key, data=prompt)
    assert Mock.models == before + 1 and json.loads(body)["id"] == "resp_sample"
    denied(key)
    print("credential isolation and local inference OK")


def run():
    bootstrap()
    denied(TOKEN)
    configure(TOKEN)
    check(TOKEN, {"accounts": []})
    key = admin(
        "client-keys/create", dict(name="test", groupIds=[], maxConcurrency=0, requestsPerMinute=0), 201
    )["plaintextKey"]
    sql(Path("/suite/accounts.sql").read_text())
    other_paths(TOKEN)
    want = expected()
    current = TOKEN
    for i in range(3):
        old, current = current, "wq_" + secrets.token_hex(32)
        configure(current)
        # 将宿主配置发布和目录同步的数据库操作留在测量区间外
        time.sleep(0.25)
        reset()
        start = time.perf_counter()
        denied(old)
        isolation(current, key)
        measure("reject batch", [(time.perf_counter() - start) * 1000], 0)
        reset()
        measure(f"cold {i + 1}", [check(current, want)], 5)
        denied(old)
        isolation(current, key)
        reset()
        assert json.loads(request(PATH + "?refresh=true", 200, current)[1]) == want
        measure("hit", [check(current, want) for _ in range(30)], 0)

    # 在缓存有效期内替换宿主观测。Grok 新旧账期都已过期，仍应按原始时间返回。
    sql("""
        UPDATE provider_accounts SET provider_quota_json =
            jsonb_set(provider_quota_json, '{rate_limit,secondary_window,used_percent}', '22')
            WHERE id='acct_c1';
        UPDATE provider_accounts SET email = null, quota_observed_at = '2024-01-16 11:59:29.456+00',
            provider_quota_json = '{"config":{"creditUsagePercent":1,"currentPeriod":{
                "type":"USAGE_PERIOD_TYPE_WEEKLY","start":"2024-01-15T00:00:00Z","end":"2024-01-22T00:00:00Z"}}}'
            WHERE id='acct_g1';
    """)
    check(current, want)
    time.sleep(5.1)
    want["accounts"][0]["weekly"]["usedPercent"] = 22
    want["accounts"][3].update(
        email=None, weekly={"usedPercent": 1, "resetAtMs": 1705881600000, "observedAtMs": 1705406369456}
    )
    barrier = threading.Barrier(12)

    def simultaneous(_):
        barrier.wait(timeout=5)
        return check(current, want)

    reset()
    with ThreadPoolExecutor(max_workers=12) as pool:
        measure("expired", list(pool.map(simultaneous, range(12))), 5)

    # 异常观测、缺失快照和日账期与正常账号并存
    sql("""
        UPDATE provider_accounts SET provider_quota_json = '{"rate_limit":{"primary_window":{"used_percent":"invalid"}}}' WHERE id='acct_c1';
        UPDATE provider_accounts SET provider_quota_json = null, quota_observed_at = null WHERE id='acct_c2';
        UPDATE provider_accounts SET provider_quota_json = '{"config":{"creditUsagePercent":80,"currentPeriod":{"type":"USAGE_PERIOD_TYPE_DAILY"}}}' WHERE id='acct_g2';
    """)
    new = "wq_" + secrets.token_hex(32)
    configure(new)
    denied(current)
    want["accounts"][0].update(weekly=None, limitReached=None)
    want["accounts"][1]["weekly"] = None
    check(new, want)
    denied(current)
    denied(key)
    check(new, want)
    fast_modes(new, key)
    inference(new, key)
    configure(None)
    denied(new)
    # 宿主不能构造账号列表时，不能把部分结果当成完整的空列表
    configure(TOKEN)
    sql("UPDATE provider_accounts SET provider_kind = '' WHERE id = 'acct_c3'")
    assert not request(PATH, 503, TOKEN)[1]
    denied(key)
    sql("UPDATE provider_accounts SET provider_kind = 'openai' WHERE id = 'acct_c3'")
    time.sleep(1.1)
    assert len(json.loads(request(PATH, 200, TOKEN)[1])["accounts"]) == 6
    print("rotation, clearing, missing data and individual failure OK")


assert subprocess.check_output(["/cpr", "--version"], text=True).strip() == "3.69.1"
sql("CREATE EXTENSION pg_stat_statements")
os.umask(0o077)
Path("deploy").mkdir()
Path("web").mkdir()
Path("web/index.html").write_text("<!doctype html>")
Path("deploy/config.yaml").write_text(f"""schema_version: 1
host:
  timezone: UTC
  listen: {{host: 127.0.0.1, port: 8080}}
  runtime_data_dir: ../runtime
  logging:
    level: error
    stdout: true
    file: {{enabled: false, directory: ../logs, retention_days: 7, max_file_size_mb: 20}}
store:
  database: {{url: 'postgres://postgres@127.0.0.1:5432/postgres', password: 'local-database-test-only'}}
  redis: {{url: 'redis://127.0.0.1:6379/', password: 'local-redis-test-only'}}
admin:
  default_username: admin@cpr.local
  default_password: '{ADMIN}'
  session_ttl_minutes: 10080
  session_absolute_ttl_minutes: 43200
api:
  asset_directory: ../web
  cors_allowed_origins: []
  request_timeout_seconds: null
  request_id_header: x-request-id
openai:
  api: {{base_url: 'http://127.0.0.1:8090/v1'}}
  stream_max_retries: 0
""")
for domain in ("chatgpt.com", "api.openai.com", "auth.openai.com", "cli-chat-proxy.grok.com", "auth.x.ai"):
    assert socket.gethostbyname(domain) == "127.0.0.1"
https = socketserver.TCPServer(("127.0.0.1", 443), HTTPS)
threading.Thread(target=https.serve_forever, daemon=True).start()
server = ThreadingHTTPServer(("127.0.0.1", 8090), Mock)
threading.Thread(target=server.serve_forever, daemon=True).start()
host = subprocess.Popen(["/cpr", "serve"])
try:
    run()
finally:
    host.terminate()
    host.wait(timeout=15)
