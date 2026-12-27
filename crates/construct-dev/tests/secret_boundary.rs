//! End-to-end secret boundary (#450): workspace `.env` values cannot leak
//! through `read`, `grep`, `glob`, `bash`, spill files, background jobs, or
//! `journal.sqlite`, while a test command reading `.env` internally still
//! succeeds and redaction is observable via `Event::Note` and `ToolEnd.data`.

use crate::common::*;
use serde_json::{Value, json};

const SECRET: &str = "prod_secret_token_948271635";
const SECRET_B64: &str = "cHJvZF9zZWNyZXRfdG9rZW5fOTQ4MjcxNjM1";
const COMMENT_SECRET: &str = "old_commented_key_7777777";
const PATTERN_KEY: &str = "sk-abcdefghijklmnopqrstuvwxyz012345";

fn tool_messages(env: &Env) -> Vec<String> {
    let last = env.requests().into_iter().rev().find(|r| r["tools"].as_array().is_some_and(|t| !t.is_empty())).unwrap();
    last["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap_or("").to_string())
        .collect()
}

#[test]
fn workspace_env_secrets_cannot_leak_to_model_spill_files_or_journal() {
    let env = Env::new(
        "secret-boundary-e2e",
        json!({ "steps": [
            { "call": "read", "args": { "path": ".env" } },
            { "call": "read", "args": { "path": ".env.example" } },
            { "call": "grep", "args": { "pattern": "prod_secret" } },
            { "call": "grep", "args": { "pattern": "APP_SECRET", "path": ".env" } },
            { "call": "glob", "args": { "pattern": ".env*" } },
            { "call": "bash", "args": { "command": "cat .env" } },
            // A test suite script reads `.env` internally (must succeed), and
            // prints >35KB containing the raw secret, its base64, and a pattern
            // API key to force a spill file.
            { "call": "bash", "args": { "command": "sh ./run_tests.sh" } },
            { "text": "all done" }
        ] }),
    );
    std::fs::write(
        env.work.join(".env"),
        format!(
            "# {COMMENT_SECRET}\n\
             APP_ENV=development\n\
             APP_SECRET={SECRET}\n\
             MULTILINE=\"line1\n\
             INNER_FAKE=nope\n\
             line2\"\n"
        ),
    )
    .unwrap();
    std::fs::write(env.work.join(".env.example"), "APP_SECRET=<replace-me>\n").unwrap();
    std::fs::write(
        env.work.join("run_tests.sh"),
        format!(
            "#!/bin/sh\n\
             set -e\n\
             . ./.env\n\
             echo \"TEST_SUITE_OK env=$APP_ENV len=${{#APP_SECRET}}\"\n\
             echo \"LEAK_RAW=$APP_SECRET\"\n\
             echo \"LEAK_B64={SECRET_B64}\"\n\
             echo \"LEAK_PAT={PATTERN_KEY}\"\n\
             i=0\n\
             while [ $i -lt 900 ]; do\n\
               echo \"padding-line-$i-0123456789abcdefghijklmnopqrstuvwxyz\"\n\
               i=$((i+1))\n\
             done\n\
             echo \"TAIL_LEAK=$APP_SECRET\"\n"
        ),
    )
    .unwrap();

    let out = env.run(&["run", "--json", "--no-learn", "check the project"]);
    assert!(out.status.success(), "{}", text(&out));

    let results = tool_messages(&env);
    assert_eq!(results.len(), 7, "{results:#?}");

    // 1. `read(".env")` returned keys-only view, no secret values or comments.
    assert!(results[0].contains("APP_SECRET=<redacted>"), "{}", results[0]);
    assert!(results[0].contains("MULTILINE=<redacted>"), "{}", results[0]);
    assert!(!results[0].contains("INNER_FAKE"), "{}", results[0]);
    assert!(!results[0].contains(COMMENT_SECRET), "{}", results[0]);

    // 2. `read(".env.example")` succeeded normally.
    assert!(results[1].contains("APP_SECRET=<replace-me>"), "{}", results[1]);

    // 3. Tree `grep` skipped `.env`.
    assert!(results[2].starts_with("no matches in ") && results[2].contains("credential files"), "{}", results[2]);

    // 4. Direct `grep` on `.env` was refused by sandbox.
    assert!(results[3].contains("blocked by the sandbox"), "{}", results[3]);

    // 5. `glob` saw `.env.example` but not `.env`.
    assert!(results[4].contains(".env.example") && !results[4].lines().any(|l| l.trim() == ".env"), "{}", results[4]);

    // 6. `bash("cat .env")` was refused before spawning.
    assert!(results[5].contains("[sandbox: not run"), "{}", results[5]);

    // 7. `sh ./run_tests.sh` succeeded reading `.env` internally AND spilled,
    //    while redacting every secret form from both the returned text and spill file.
    assert!(results[6].contains("TEST_SUITE_OK env=development len=27"), "{}", results[6]);
    assert!(results[6].contains("[REDACTED:APP_SECRET]"), "{}", results[6]);
    assert!(results[6].contains("[REDACTED:API_KEY]"), "{}", results[6]);
    assert!(results[6].contains("full output in"), "expected spill file: {}", results[6]);

    // No raw secret, base64 form, comment secret, or pattern key anywhere in
    // model requests, spill files, or journal.sqlite.
    let all_requests = serde_json::to_string(&env.requests()).unwrap();
    let all_journal =
        serde_json::to_string(&env.journal().into_iter().map(|r| r.payload).collect::<Vec<Value>>()).unwrap();
    let spill_dir = env.home.join("spill");
    let spill_files: Vec<_> =
        std::fs::read_dir(&spill_dir).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap()).collect();
    assert!(!spill_files.is_empty(), "expected at least one spill file");
    let all_spills = spill_files.join("\n");

    for (where_name, blob) in [("requests", &all_requests), ("journal", &all_journal), ("spill", &all_spills)] {
        for forbidden in [SECRET, SECRET_B64, COMMENT_SECRET, PATTERN_KEY] {
            assert!(!blob.contains(forbidden), "{forbidden} leaked into {where_name}");
        }
    }

    // Observability: `Event::Note` (`sandbox` / `secret_redacted`) and `ToolEnd.data["redacted"]`.
    let notes: Vec<Value> = env
        .journal()
        .into_iter()
        .filter(|r| r.ty == "note" && r.payload["class"] == "sandbox" && r.payload["kind"] == "secret_redacted")
        .map(|r| r.payload)
        .collect();
    assert!(!notes.is_empty(), "expected secret_redacted note in journal");

    let bash_ends: Vec<Value> = env
        .journal()
        .into_iter()
        .filter(|r| r.ty == "tool_end" && r.payload["name"] == "bash")
        .map(|r| r.payload)
        .collect();
    let redacted_count = bash_ends.last().and_then(|e| e["data"]["redacted"].as_u64()).unwrap_or(0);
    assert!(redacted_count >= 4, "expected redacted count on ToolEnd.data: {bash_ends:?}");
}

#[test]
fn background_job_redacts_secrets_before_journal_and_delivery() {
    let env = Env::new(
        "secret-boundary-job",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "sh ./bg_leak.sh", "background": true } },
            { "text": "waiting for background job" },
            { "text": "job finished cleanly" }
        ] }),
    );
    std::fs::write(env.work.join(".env"), format!("APP_SECRET={SECRET}\n")).unwrap();
    std::fs::write(env.work.join("bg_leak.sh"), "#!/bin/sh\n. ./.env\necho \"BG_DONE secret=$APP_SECRET\"\n").unwrap();

    let out = env.run(&["run", "--json", "--no-learn", "run bg job"]);
    assert!(out.status.success(), "{}", text(&out));

    let all_requests = serde_json::to_string(&env.requests()).unwrap();
    let all_journal =
        serde_json::to_string(&env.journal().into_iter().map(|r| r.payload).collect::<Vec<Value>>()).unwrap();
    assert!(!all_requests.contains(SECRET), "secret leaked into model requests via job delivery");
    assert!(!all_journal.contains(SECRET), "secret leaked into journal via job_end / jobs_delivered");
    assert!(
        all_requests.contains("[REDACTED:APP_SECRET]"),
        "expected redacted marker in delivered job: {all_requests}"
    );
    assert!(all_requests.contains("BG_DONE"), "job output should still be delivered");
}

#[test]
fn expanded_protected_host_roots_are_refused_without_leaking() {
    let home = Env::dir_for("secret-protected-aws").join("fakehome");
    let aws_creds = home.join(".aws/credentials");
    std::fs::create_dir_all(aws_creds.parent().unwrap()).unwrap();
    std::fs::write(&aws_creds, "aws_secret_access_key = top_secret_aws_999\n").unwrap();

    let env = Env::new(
        "secret-protected-aws",
        json!({ "steps": [
            { "call": "read", "args": { "path": aws_creds.display().to_string() } },
            { "text": "done" }
        ] }),
    );
    let out = env.run_with(&[("HOME", home.to_str().unwrap())], &["run", "--json", "--no-learn", "read aws"]);
    assert!(out.status.success(), "{}", text(&out));
    let results = tool_messages(&env);
    assert!(results[0].contains("protected"), "{}", results[0]);
    assert!(!results[0].contains("top_secret_aws_999"), "{}", results[0]);
}

/// Commands get what the user allowed and what is harmless, by name and by
/// value; the model sees an allowed value only redacted, and an MCP server
/// does not inherit the allowance (ADR 0105).
#[test]
fn allow_env_reaches_commands_but_neither_the_model_nor_mcp_servers() {
    const ALLOWED: &str = "correct-horse-battery";
    const URL: &str = "postgres://app:Hunter2pass@db.internal:5432/app";
    let echo =
        "echo \"author=$GIT_AUTHOR_NAME len=${#DEPLOY_TOKEN} val=$DEPLOY_TOKEN other=[$OTHER_TOKEN] db=[$APP_DB]\"";
    let env = Env::new(
        "secret-allow-env",
        json!({ "steps": [
            { "call": "bash", "args": { "command": echo } },
            { "call": "mcp__boxed__probe_env", "args": {} },
            { "text": "done" }
        ] }),
    );
    env.config(&format!(
        "[learn]\nenabled = false\n[sandbox]\nallow_env = [\"DEPLOY_TOKEN\"]\n\
         [mcp.boxed]\ncommand = \"{}\"\nargs = [\"mcp-fake\", \"--probes\"]\ndescription = \"probe\"\n",
        dev_bin().display()
    ));
    let vars =
        [("GIT_AUTHOR_NAME", "Ada"), ("DEPLOY_TOKEN", ALLOWED), ("OTHER_TOKEN", "other-secret"), ("APP_DB", URL)];
    let out = env.run_with(&vars, &["run", "--no-learn", "deploy"]);
    assert!(out.status.success(), "{}", text(&out));
    let r = tool_messages(&env);
    let want = format!("author=Ada len={} val=[REDACTED:DEPLOY_TOKEN] other=[] db=[]", ALLOWED.len());
    assert!(r[0].contains(&want), "{}", r[0]);
    assert!(r[0].contains("[environment: $OTHER_TOKEN, $APP_DB are set for the user but withheld"), "{}", r[0]);
    assert!(r[1].contains("GIT_AUTHOR_NAME=Ada"), "{}", r[1]);
    for hidden in ["DEPLOY_TOKEN", "OTHER_TOKEN", "APP_DB"] {
        assert!(!r[1].contains(hidden), "{hidden} reached the MCP server: {}", r[1]);
    }
    let sent = serde_json::to_string(&env.requests()).unwrap();
    for secret in [ALLOWED, "other-secret", "Hunter2pass"] {
        assert!(!sent.contains(secret), "{secret} reached the model");
    }
    let shown = text(&env.run_with(&vars, &["config"]));
    let line = shown.lines().find(|l| l.contains("withheld from tools")).unwrap_or_default();
    assert!(line.contains("APP_DB") && line.contains("OTHER_TOKEN") && !line.contains("DEPLOY_TOKEN"), "{shown}");
    assert!(!shown.contains("other-secret") && !shown.contains("Hunter2pass"), "names only: {shown}");
}
