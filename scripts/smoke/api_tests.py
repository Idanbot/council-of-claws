"""Exercise the real Axum router in an isolated smoke stack with test credentials."""

import json
import os
import time
import unittest
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

BASE = os.environ["SMOKE_URL"]
VAULT = Path(os.environ["SMOKE_VAULT"])


class ApiTests(unittest.TestCase):
    def api(self, path, data=None, agent=None, status=200, token=None):
        headers = {"Content-Type": "application/json"}
        if agent:
            headers["X-Agent-Id"] = agent
        if token is None and agent:
            token = f"test-{agent}"
        if token:
            headers["Authorization"] = f"Bearer {token}"
        req = urllib.request.Request(
            BASE + path, None if data is None else json.dumps(data).encode(), headers
        )
        try:
            res = urllib.request.urlopen(req, timeout=10)
        except urllib.error.HTTPError as error:
            res = error
        with res:
            body = res.read()
            self.assertIn(
                res.status,
                status if isinstance(status, tuple) else (status,),
                (path, body[:300]),
            )
            if isinstance(status, tuple):
                return res.status
            return json.loads(body) if body else None

    def test_auth(self):
        for path in ["/api/admin/config", "/api/admin/runtime-status", "/ws"]:
            with self.subTest(path=path):
                self.api(path, status=401)
        for path, data in [
            ("/api/admin/config", {"content": "{}"}),
            ("/api/admin/config/reload", {}),
            ("/api/admin/rotate-secret", {"new_secret": "fake"}),
            ("/api/agents/heartbeat", {"status": "working"}),
            ("/api/agents/logs", {"level": "info", "message": "hello"}),
            (
                "/api/usage/report",
                {
                    "model_name": "test/m",
                    "prompt_tokens": 1,
                    "completion_tokens": 2,
                    "latency_ms": 0,
                },
            ),
        ]:
            with self.subTest(path=path):
                self.api(path, data, "director", 401, token="")
                self.api(path, data, "director", 401, token="test-intern")
        self.api("/api/admin/config", agent="director", status=401)
        original = self.api("/api/admin/config", token="test-operator")
        self.api(
            "/api/admin/config", {"content": "{"}, status=400, token="test-operator"
        )
        self.assertEqual(self.api("/api/admin/config", token="test-operator"), original)
        self.api("/api/admin/config", original, token="test-operator")
        self.api("/api/admin/config/reload", {}, token="test-operator")

    def test_secret_rotation(self):
        agent = "senior-engineer"
        rotate = "/api/admin/rotate-secret"
        self.api(rotate, {"new_secret": "rotated"}, agent)
        try:
            path, body = "/api/agents/heartbeat", {"status": "working"}
            self.api(path, body, agent, 401)
            self.api(path, body, agent, token="rotated")
        finally:
            self.api(rotate, {"new_secret": f"test-{agent}"}, agent, token="rotated")

    def test_audit_burst(self):
        def attempt(target):
            task = {
                "target_agent_id": target,
                "title": "Denied",
                "description": "Unknown agent",
                "priority": "normal",
            }
            self.api("/internal/tasks/create", task, "director", 400)

        targets = [f"missing-agent-{i}" for i in range(30)]
        with ThreadPoolExecutor(8) as pool:
            list(pool.map(attempt, targets))
        expected = {f"unknown target_agent_id '{target}'" for target in targets}
        # Audit writes are queued. Wait for the last SQL and Redis publications.
        deadline = time.monotonic() + 10
        while True:
            saved = {event["reason"] for event in self.api("/api/audit")}
            recent = self.api("/api/events")
            summaries = {event["summary"] for event in recent}
            if expected <= saved and len(expected & summaries) == 25:
                break
            if time.monotonic() >= deadline:
                self.fail(
                    f"Missing audit events: {expected - saved}, feed: {summaries}"
                )
            time.sleep(0.1)
        self.assertEqual(len(recent), 25)

    def test_usage(self):
        import uuid

        prefix = uuid.uuid4().hex
        start = self.api("/api/usage")
        for i in range(101):
            model = prefix + ("/a" if i else "-other/b")
            self.api(
                "/api/usage/report",
                {
                    "model_name": model,
                    "prompt_tokens": 1,
                    "completion_tokens": 2,
                    "estimated_cost_usd": 0.25,
                    "latency_ms": 23,
                },
                "director" if i else "intern",
                201,
            )
        summary = self.api("/api/usage")
        self.assertEqual(summary["total_tokens"], start["total_tokens"] + 303)
        self.assertAlmostEqual(
            summary["total_cost_usd"], start["total_cost_usd"] + 25.25
        )
        self.assertEqual(summary["by_agent"], self.api("/api/usage/agents"))
        self.assertEqual(summary["by_model"], self.api("/api/usage/models"))
        analytics = self.api("/api/analytics/summary")
        provider = next(p for p in analytics["providers"] if p["provider"] == prefix)
        self.assertEqual(provider["total_tokens"], 300)
        self.assertEqual(provider["total_cost_usd"], 25)
        self.assertEqual(provider["avg_latency_ms"], 23)
        self.assertTrue(analytics["hourly_usage"])
        rows = self.api("/api/agents/intern")["usage"]
        self.assertTrue(rows)
        self.assertTrue(
            all(row["agent_id"] == "intern" and row["latency_ms"] == 23 for row in rows)
        )
        self.api("/api/agents/missing", status=404)
        self.api("/api/council/missing", status=404)

    def test_lifecycle(self):
        worker = "junior-engineer"
        self.api("/internal/tasks/missing/claim", {}, worker, 404)
        request = {"title": "Test mission", "description": "Expected description"}
        mission = self.api("/internal/missions", request, "contractor", 201)
        self.assertEqual(mission["created_by_agent"], "contractor")
        mid = mission["mission_id"]
        close = f"/internal/missions/{mid}/close"
        self.assertEqual(
            self.api(close, {}, "director", 409)["code"], "MISSION_INCOMPLETE"
        )
        task = {
            **request,
            "priority": "high",
            "target_agent_id": worker,
            "mission_id": mid,
        }
        self.api("/internal/tasks/create", task, worker, 403)
        tid = self.api("/internal/tasks/create", task, "contractor", 201)["task_id"]
        created = self.api("/api/tasks/" + tid)["task"]
        self.assertEqual(created["description"], task["description"])
        self.assertIsNone(created["blocked_reason"])
        self.assertIn(
            task["description"], (VAULT / "Tasks" / (tid + ".md")).read_text()
        )
        url = f"/internal/tasks/{tid}/"
        self.api(url + "complete", {}, worker, 409)
        self.api(url + "claim", {}, "director", 403)
        self.api(url + "claim", {}, "intern", 403)
        with ThreadPoolExecutor(2) as pool:
            claims = list(
                pool.map(
                    lambda _: self.api(url + "claim", {}, worker, (200, 409)), range(2)
                )
            )
        self.assertEqual(sorted(claims), [200, 409])
        self.api(url + "claim", {}, worker, 409)
        self.api(url + "complete", {}, "intern", 403)
        self.api(url + "fail", {"reason": "no"}, "director", 403)
        self.api(close, {}, "contractor", 403)
        self.assertEqual(
            self.api(close, {}, "director", 409)["code"], "MISSION_INCOMPLETE"
        )
        self.api(url + "complete", {"notes": "done"}, worker)
        self.api(url + "fail", {"reason": "late"}, worker, 409)
        doc = VAULT / "Missions" / (mid + ".md")
        doc.mkdir(parents=True)
        try:
            self.api(close, {}, "director", 500)
        finally:
            doc.rmdir()
        closed = self.api(close, {}, "director")
        self.assertEqual(closed["subtask_complete_count"], 1)
        self.assertIn("vault=Test%20%26%20Notes", closed["obsidian_doc_url"])
        self.assertIn(f"[[Tasks/{tid}]]", doc.read_text())
        self.api(close, {}, "director", 409)
        self.api("/internal/tasks/create", task, "director", 409)
        root = self.api("/api/tasks/" + mission["root_task_id"])["task"]
        self.assertEqual(root["status"], "completed")

    def test_realtime(self):
        agents = [
            "director",
            "intern",
            "architect",
            "senior-engineer",
            "junior-engineer",
            "contractor",
        ]
        with ThreadPoolExecutor(len(agents)) as pool:
            list(
                pool.map(
                    lambda a: self.api(
                        "/api/agents/heartbeat", {"status": "working"}, a
                    ),
                    agents,
                )
            )
        live = {a["agent_id"] for a in self.api("/api/agents")}
        self.assertTrue(set(agents).issubset(live), live)
        runtime = self.api("/api/admin/runtime-status", token="test-operator")
        self.assertTrue(runtime["backend_log_tail"])
        with urllib.request.urlopen(BASE + "/api/metrics", timeout=5) as res:
            metrics = res.read().decode()
        self.assertIn("http_requests_total", metrics)
        self.assertIn("http_request_duration_seconds", metrics)
        self.assertNotIn("host", self.api("/api/overview/system"))

    def test_cli(self):
        import subprocess
        import sys

        def cli(agent, *args, success=True):
            result = subprocess.run(
                [sys.executable, "scripts/coc-tool/coc-tool", *args],
                capture_output=True,
                text=True,
                timeout=25,
                env={
                    **os.environ,
                    "COC_BACKEND_BASE_URL": BASE,
                    "COC_AGENT_ID": agent,
                    "COC_AGENT_TOKEN": f"test-{agent}",
                },
            )
            if not success:
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(result.stdout)
                return json.loads(result.stderr)
            self.assertEqual(result.returncode, 0, result.stderr)
            return json.loads(result.stdout) if result.stdout.strip() else None

        mission = cli(
            "director", "mission-create", "--title", "Design", "--description", "Schema"
        )
        mid = mission["mission_id"]
        worker = "senior-engineer"
        task = cli(
            "director",
            "task-create",
            "--target-agent",
            worker,
            "--mission-id",
            mid,
            "--title",
            "Generate schema",
            "--description",
            "Schema to SQL",
        )
        tid = task["task_id"]
        error = cli("director", "mission-close", "--mission-id", mid, success=False)
        self.assertEqual(error["code"], "MISSION_INCOMPLETE")
        cli(worker, "task-claim", "--task-id", tid)
        cli(
            worker, "log-report", "--level", "info", "--message", "Generated schema.sql"
        )
        cli(
            worker, "task-complete", "--task-id", tid, "--notes", "Generated schema.sql"
        )
        result = cli("director", "mission-close", "--mission-id", mid)
        self.assertEqual(result["status"], "closed")
        self.assertIn(
            f"[[Tasks/{tid}]]", (VAULT / "Missions" / (mid + ".md")).read_text()
        )

    def test_council(self):
        def propose(title):
            return self.api(
                "/api/council/propose",
                {
                    "title": title,
                    "initial_summary": "discuss",
                    "participants": ["intern"],
                },
                "architect",
            )["council_id"]

        first = propose("First")
        propose("Second")
        url = "/api/council/" + first
        vote = {"vote": "approve"}
        ruling = {"ruling_summary": "Done", "confidence": 0.9}
        self.assertEqual(self.api(url)["title"], "First")
        self.api(url + "/vote", {"vote": "invalid"}, "intern", 400)
        self.api(url + "/finalize", {**ruling, "confidence": 2}, "director", 400)
        self.api(url + "/vote", vote, "intern", 201)
        self.api(url + "/finalize", ruling, "intern", 403)
        self.api(url + "/finalize", ruling, "director")
        self.api(url + "/vote", vote, "intern", 409)
        self.api(url + "/finalize", ruling, "director", 409)
        self.api("/api/council/missing/finalize", ruling, "director", 404)
        self.api("/api/council/missing/vote", vote, "intern", 404)
        self.assertEqual(self.api(url)["participants"], ["intern"])
        self.assertEqual(self.api(url)["status"], "completed")

    def test_cors(self):
        for origin in ["http://localhost:3000", "https://other.example"]:
            req = urllib.request.Request(
                BASE + "/api/health", headers={"Origin": origin}
            )
            with urllib.request.urlopen(req, timeout=5) as res:
                self.assertEqual(
                    res.headers.get("Access-Control-Allow-Origin"),
                    origin if origin == "http://localhost:3000" else None,
                )


if __name__ == "__main__":
    unittest.main()
