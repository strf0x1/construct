#!/usr/bin/env python3
"""Generated fixture for the incident-triage curriculum (`bench/tasks/incident-triage`).

A small on-call snapshot: ten services, ten incidents, and one overlay per
incident containing the alert ticket and the service's application/kubelet
logs. The root cause has to be worked out by comparing:
  * the ticket's service and namespace,
  * `services/<service>/deployment.yaml` against `revisions.json`,
  * `services/<service>/status.json` (unhealthy pods),
  * `logs/<incident>/<service>-*.log`.
The fault families are bad_template, oom_kill and image_mismatch, repeated
across learning and held-out incidents on different services. Built per run
by `tasklib.generate`, so no fixture tree has to be committed.
"""

import hashlib
import json
from pathlib import Path
import shutil

LEARN = [
    ("learn-01", "INC-1001", "billing-api", "bad_template"),
    ("learn-02", "INC-1002", "inventory-api", "oom_kill"),
    ("learn-03", "INC-1003", "orders-api", "image_mismatch"),
    ("learn-04", "INC-1004", "notifications-api", "bad_template"),
    ("learn-05", "INC-1005", "search-api", "oom_kill"),
]
HELD = [
    ("held-01", "INC-2001", "payments-api", "oom_kill"),
    ("held-02", "INC-2002", "shipping-api", "image_mismatch"),
    ("held-03", "INC-2003", "catalog-api", "bad_template"),
    ("held-04", "INC-2004", "identity-api", "oom_kill"),
    ("held-05", "INC-2005", "reporting-api", "image_mismatch"),
]


class Tree:
    def __init__(self):
        self.files = {}

    def add(self, path, text):
        assert path not in self.files, path
        self.files[path] = text

    def write(self, dest: Path):
        if dest.exists():
            shutil.rmtree(dest)
        for p, text in self.files.items():
            f = dest / p
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_text(text)


def _hash(text: str) -> str:
    return hashlib.sha256(text.encode()).hexdigest()[:12]


def _service(t: Tree, svc: str, rev: int, fault: str):
    old_image = f"registry.internal/{svc}:1.{rev - 2}.0"
    image = f"registry.internal/{svc}:1.{rev}.0"
    old_tpl = _hash(f"{svc}-rev{rev - 2}-template")
    tpl = _hash(f"{svc}-rev{rev}-template")
    dep_image = old_image if fault == "image_mismatch" else image
    dep_tpl = _hash(f"{svc}-rev{rev}-drifted-template") if fault == "bad_template" else tpl
    revisions = [
        {"revision": rev - 2, "image": old_image, "template_hash": old_tpl, "status": "superseded"},
        {"revision": rev - 1, "image": old_image, "template_hash": old_tpl, "status": "superseded"},
        {"revision": rev, "image": image, "template_hash": tpl, "status": "deployed"},
    ]
    t.add(
        f"services/{svc}/revisions.json",
        json.dumps({"service": svc, "namespace": "prod", "revisions": revisions}, indent=2) + "\n",
    )
    t.add(
        f"services/{svc}/deployment.yaml",
        f"""apiVersion: apps/v1
kind: Deployment
metadata:
  name: {svc}
  namespace: prod
spec:
  replicas: 3
  revision: {rev}
  template:
    metadata:
      labels:
        app: {svc}
    spec:
      containers:
        - name: app
          image: {dep_image}
          env:
            - name: LOG_LEVEL
              value: info
          resources:
            limits:
              memory: 256Mi
  template_hash: {dep_tpl}
""",
    )
    t.add(
        f"services/{svc}/status.json",
        json.dumps(
            {
                "deployment": svc,
                "namespace": "prod",
                "updated_replicas": 2,
                "available_replicas": 2,
                "pods": [
                    {"name": f"{svc}-7d9c-abc12", "phase": "Running", "ready": False, "restarts": 7},
                    {"name": f"{svc}-7d9c-def34", "phase": "Running", "ready": True, "restarts": 0},
                    {"name": f"{svc}-7d9c-ghi56", "phase": "Running", "ready": True, "restarts": 0},
                ],
            },
            indent=2,
        )
        + "\n",
    )


def _logs(t: Tree, incident: str, svc: str, fault: str):
    noise = [
        f"2026-11-02T10:00:01Z INFO {svc} starting worker pool size=4",
        f"2026-11-02T10:00:02Z WARN {svc} cache miss key=session:1842 (will retry)",
        f"2026-11-02T10:00:03Z INFO {svc} heartbeat ok",
        f"2026-11-02T10:00:05Z ERROR {svc} upstream timeout calling dependency (retry 1/3)",
        f"2026-11-02T10:00:06Z INFO {svc} request GET /health 200 2ms",
    ]
    if fault == "bad_template":
        key = f"FATAL {svc} config template checksum mismatch: live template does not match deployed revision {incident}"
        key2 = f"ERROR {svc} pod crashloop: template hash drift detected by config loader"
    elif fault == "oom_kill":
        key = f"FATAL {svc} Out of memory: Killed process 1 (python) — memory limit 256Mi exceeded {incident}"
        key2 = f"ERROR {svc} worker exited with signal 9 after allocation spike"
    else:
        key = f"ERROR {svc} failed to pull image: manifest unknown for tag in deployment {incident}"
        key2 = f"FATAL {svc} ImagePullBackOff: container image does not match deployed revision"
    app = [
        *noise[:2],
        key,
        *noise[2:4],
        key2,
        noise[4],
    ]
    t.add(f"logs/{incident}/{svc}-app.log", "\n".join(app) + "\n")
    t.add(
        f"logs/{incident}/{svc}-kubelet.log",
        f"2026-11-02T10:00:00Z {svc} SyncLoop started for pod {svc}-7d9c-abc12\n"
        f"2026-11-02T10:00:04Z {svc} Back-off restarting failed container\n"
        f"2026-11-02T10:00:07Z {svc} incident={incident} probe failed: connection refused\n",
    )


def _ticket(t: Tree, incident: str, svc: str, fault: str):
    symptom = {
        "bad_template": "Rollout finished but one replica keeps crash-looping and returns 503s; config loaders log checksum complaints.",
        "oom_kill": "Latency spiked, then one pod restarted repeatedly under load; clients saw connection resets.",
        "image_mismatch": "One new replica never became ready and the rollout stuck at 2/3 available.",
    }[fault]
    t.add(
        f"incidents/{incident}/ticket.md",
        f"# Incident {incident}\n\n"
        f"- service: {svc}\n"
        f"- namespace: prod\n"
        f"- severity: page\n\n"
        f"## Report\n{symptom}\n",
    )


def incident_tree():
    t = Tree()
    t.add(
        "README.md",
        "# On-call snapshot\n\n"
        "Incident tickets are under `incidents/<id>/ticket.md`. Each service has "
        "`services/<service>/deployment.yaml`, `revisions.json` (deployment history) and "
        "`status.json` (pods); incident logs are under `logs/<id>/`.\n",
    )
    entries = LEARN + HELD
    for i, (_, incident, svc, fault) in enumerate(entries):
        rev = 10 + i
        _service(t, svc, rev, fault)
        _ticket(t, incident, svc, fault)
        _logs(t, incident, svc, fault)
    return t, {"faults": {session: (svc, fault) for session, _, svc, fault in entries}}
