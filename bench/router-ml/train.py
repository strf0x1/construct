#!/usr/bin/env python3
"""Train a traditional-ML router classifier on the labeled route eval cases.

TF-IDF features (word unigrams + bigrams) + logistic regression, one binary
model per group and per skill. No sklearn; numpy only. Trained on routes.jsonl,
scored on routes_holdout.jsonl.
"""
import json, math, re, sys
import numpy as np
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent

def words(s):
    return re.findall(r"[a-z0-9]+", s.lower())

def features(s):
    ws = words(s)
    feats = []
    for w in ws:
        if len(w) > 1:
            feats.append(w)
    for i in range(len(ws) - 1):
        a, b = ws[i], ws[i + 1]
        if len(a) > 1 and len(b) > 1:
            feats.append(a + " " + b)
    return feats

def load_cases(name):
    cases = []
    for line in (ROOT / "bench/jev" / name).read_text().splitlines():
        line = line.strip()
        if not line:
            continue
        c = json.loads(line)
        cases.append(c)
    return cases

def group_key(g):
    return g  # groups are already label strings like "web", "memory", "mcp:github"

def build_matrix(cases, vocab):
    X = np.zeros((len(cases), len(vocab)), dtype=np.float64)
    for i, c in enumerate(cases):
        ws = features(c["request"])
        tf = {}
        for f in ws:
            tf[f] = tf.get(f, 0) + 1
        for f, t in tf.items():
            j = vocab.get(f)
            if j is not None:
                X[i, j] = 1.0 + math.log(t)
    return X

def idf(cases, vocab):
    # smoothed IDF
    df = {}
    for c in cases:
        for f in set(features(c["request"])):
            df[f] = df.get(f, 0) + 1
    n = len(cases)
    return {f: math.log((1 + n) / (1 + df.get(f, 0))) + 1.0 for f in vocab}

def train_logistic(X, y, alpha=1.0, lr=0.5, iters=200):
    n, d = X.shape
    w = np.zeros(d)
    b = 0.0
    for it in range(iters):
        z = X @ w + b
        p = 1.0 / (1.0 + np.exp(-z))
        grad_w = X.T @ (p - y) / n + alpha * w / n
        grad_b = (p - y).mean()
        w -= lr * grad_w
        b -= lr * grad_b
    return w, b

def predict_logistic(X, w, b):
    z = X @ w + b
    return 1.0 / (1.0 + np.exp(-z))

def main():
    train_cases = load_cases("routes.jsonl")
    holdout_cases = load_cases("routes_holdout.jsonl")
    all_cases = train_cases + holdout_cases

    # Vocabulary from the training set only (holdout is untouched).
    train_feats = set()
    for c in train_cases:
        train_feats.update(features(c["request"]))
    vocab = {f: i for i, f in enumerate(sorted(train_feats))}
    N = len(vocab)
    print(f"vocab: {N} features")

    # IDF over training set
    idf_map = idf(train_cases, vocab)

    # TF-IDF
    def tfidf(cases):
        X = build_matrix(cases, vocab)
        idf_vec = np.array([idf_map[f] for f in vocab.keys()], dtype=np.float64)
        return X * idf_vec

    Xtr = tfidf(train_cases)
    Xho = tfidf(holdout_cases)

    # Groups: all groups appearing in training labels
    group_names = sorted({g for c in train_cases for g in c["groups"]})
    print("groups:", group_names)

    # Skills: all skills in the library
    lib = json.loads((ROOT / "bench/jev/library.json").read_text())
    skill_names = sorted(lib["skills"])
    print("skills:", len(skill_names))

    # Train per-group binary classifiers
    group_models = {}
    for g in group_names:
        y = np.array([1.0 if g in c["groups"] else 0.0 for c in train_cases])
        if y.sum() < 2 or y.sum() == len(y):
            print(f"  group {g}: too few positive cases ({int(y.sum())}), skipping")
            continue
        w, b = train_logistic(Xtr, y, alpha=1.0, lr=0.5, iters=300)
        group_models[g] = {"w": w.tolist(), "b": b}
        train_acc = (predict_logistic(Xtr, w, b) >= 0.5).astype(float) == y
        print(f"  group {g}: train acc {train_acc.mean():.2f} (pos {int(y.sum())})")

    # Train per-skill binary classifiers
    skill_models = {}
    for s in skill_names:
        y = np.array([1.0 if s in c["skills"] else 0.0 for c in train_cases])
        if y.sum() < 2 or y.sum() == len(y):
            continue
        w, b = train_logistic(Xtr, y, alpha=1.0, lr=0.5, iters=300)
        skill_models[s] = {"w": w.tolist(), "b": b}
        train_acc = (predict_logistic(Xtr, w, b) >= 0.5).astype(float) == y
        print(f"  skill {s}: train acc {train_acc.mean():.2f} (pos {int(y.sum())})")

    # Score on holdout
    print("\n== holdout ==")
    group_ok = 0
    skill_ok = 0
    for i, c in enumerate(holdout_cases):
        pred_groups = sorted(g for g, m in group_models.items() if predict_logistic(Xho[[i]], np.array(m["w"]), m["b"])[0] >= 0.5)
        want_groups = sorted(c["groups"])
        ok_g = pred_groups == want_groups
        group_ok += ok_g
        # top-1 skill
        skill_probs = {s: predict_logistic(Xho[[i]], np.array(m["w"]), m["b"])[0] for s, m in skill_models.items()}
        top = max(skill_probs.items(), key=lambda kv: kv[1]) if skill_probs else (None, 0.0)
        pred_skill = top[0] if top[1] >= 0.5 else None
        want_skill = c["skills"][0] if c["skills"] else None
        ok_s = pred_skill == want_skill
        skill_ok += ok_s
        if not ok_g or not ok_s:
            print(f"  {'G' if not ok_g else ' '}{'S' if not ok_s else ' '} {c['request'][:60]!r} pred {pred_groups} want {want_groups}  skill {pred_skill} want {want_skill}")
    print(f"holdout: groups {group_ok}/{len(holdout_cases)}  skills {skill_ok}/{len(holdout_cases)}")

    # Save artifact
    artifact = {
        "vocab": list(vocab.keys()),
        "idf": [idf_map[f] for f in vocab.keys()],
        "group_models": {g: {"w": m["w"], "b": m["b"]} for g, m in group_models.items()},
        "skill_models": {s: {"w": m["w"], "b": m["b"]} for s, m in skill_models.items()},
    }
    out = HERE / "router-ml.json"
    out.write_text(json.dumps(artifact))
    print(f"\nwrote {out} ({out.stat().st_size} bytes)")

if __name__ == "__main__":
    main()
