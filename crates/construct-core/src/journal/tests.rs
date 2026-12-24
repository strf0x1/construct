//! The journal's promise, in tests: append then read back in seq order,
//! full-text search, one migration, and per-directory sessions.
use super::*;
use crate::llm::Message;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("construct-journal-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d.join("journal.sqlite")
}

#[test]
fn rows_project_back_to_the_conversation_and_fts_indexes_messages() {
    let f = tmp("project");
    let db = Journal::open(&f).unwrap();
    let msgs = [Message::system("sys"), Message::user("hi"), Message::text("assistant", "hello")];
    for m in &msgs {
        db.append("s", &Event::for_message(m.clone())).unwrap();
        db.append("s", &Event::TurnStart).unwrap();
    }
    // Stream deltas are not kept.
    db.append("s", &Event::Text { text: "hel".into() }).unwrap();
    let all = db.since("s", 0).unwrap();
    assert_eq!(all.len(), 6);
    assert_eq!(project(all.iter().map(|e| &e.event)).unwrap(), msgs);
    assert_eq!(db.last_seq("s").unwrap(), all[5].seq);
    // FTS follows inserts: user and assistant text is indexed, the system
    // prompt is not. The journal is append-only; nothing deletes these rows.
    let hits = |q: &str| -> i64 {
        db.conn.query_row("SELECT count(*) FROM events_fts WHERE events_fts MATCH ?1", [q], |r| r.get(0)).unwrap()
    };
    assert_eq!((hits("hi"), hits("hello"), hits("sys")), (1, 1, 0));
}

#[test]
fn batch_append_commits_a_group_in_seq_order() {
    let f = tmp("batch");
    let db = Journal::open(&f).unwrap();
    let msgs = [Message::user("question"), Message::tool("call_1", "one"), Message::tool("call_2", "two")];
    let events: Vec<Event> = msgs.iter().cloned().map(Event::for_message).collect();
    db.append_batch("s", &events).unwrap();
    let all = db.since("s", 0).unwrap();
    assert_eq!(all.len(), 3);
    assert!(all.windows(2).all(|w| w[0].seq + 1 == w[1].seq));
    assert_eq!(project(all.iter().map(|e| &e.event)).unwrap(), msgs);
    let hits = |q: &str| -> i64 {
        db.conn.query_row("SELECT count(*) FROM events_fts WHERE events_fts MATCH ?1", [q], |r| r.get(0)).unwrap()
    };
    assert_eq!((hits("question"), hits("one"), hits("two")), (1, 1, 1));
}

#[test]
fn readers_skip_unknown_types_and_fields() {
    let f = tmp("unknown");
    let db = Journal::open(&f).unwrap();
    db.append("s", &Event::User { message: Message::user("a") }).unwrap();
    db.conn
        .execute(
            "INSERT INTO events (session_id, type, v, at_ms, payload) VALUES ('s', 'from_the_future', 1, 0, '{\"event\":\"from_the_future\",\"x\":1}')",
            [],
        )
        .unwrap();
    db.conn
        .execute(
            "INSERT INTO events (session_id, type, v, at_ms, payload) VALUES ('s', 'turn_end', 1, 0, '{\"event\":\"turn_end\",\"steps\":1,\"prompt\":0,\"completion\":0,\"ms\":0,\"interrupted\":false,\"new_field\":true}')",
            [],
        )
        .unwrap();
    let got = db.since("s", 0).unwrap();
    assert_eq!(got.len(), 2);
    assert!(matches!(got[1].event, Event::TurnEnd { steps: 1, .. }));
}

#[test]
fn wal_commits_are_fsynced_before_append_returns() {
    // `synchronous=FULL` is the promise `Writer::emit` relies on: the row is
    // on disk before the event is sent, so a VMM or host death cannot return a
    // session missing what the client already saw (construct#161).
    let f = tmp("durable");
    let db = Journal::open(&f).unwrap();
    let sync: i64 = db.conn.query_row("PRAGMA synchronous", [], |r| r.get(0)).unwrap();
    let mode: String = db.conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
    assert_eq!((mode.as_str(), sync), ("wal", 2), "WAL with FULL synchronous");
    db.append("s", &Event::User { message: Message::user("written") }).unwrap();
    // Reopening reads the row back from the file, not from this connection.
    let path = f.clone();
    drop(db);
    let db = Journal::open(&path).unwrap();
    assert_eq!(db.since("s", 0).unwrap().len(), 1);
}

#[test]
fn a_new_project_directory_and_its_wal_are_linked() {
    // #163: FULL fsyncs the WAL file, not the directory entry that names it.
    // A VMM death drops the entry, so opening a missing path syncs the
    // directories it creates and the first commit syncs the one holding the
    // database and WAL. This asserts the files are there; the page-cache loss
    // itself needs Deck's VM run.
    let base = std::env::temp_dir().join(format!("construct-journal-dirs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let projects = base.join("home").join("projects");
    let f = projects.join("p1").join("journal.sqlite");
    let db = Journal::open(&f).unwrap();
    db.append("s", &Event::User { message: Message::user("x") }).unwrap();
    assert!(projects.is_dir(), "the missing directory chain was created");
    assert!(f.exists());
    assert!(PathBuf::from(format!("{}-wal", f.display())).exists(), "the first commit created the WAL");
    // The same handle the journal uses accepts fsync on this platform.
    sync_dir(f.parent().unwrap()).unwrap();
}

#[test]
fn open_migrates_once_and_reopens() {
    let f = tmp("migrate");
    drop(Journal::open(&f).unwrap());
    let db = Journal::open(&f).unwrap();
    let v: i64 = db.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    let mode: String = db.conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
    assert_eq!((v, mode.as_str()), (VERSION, "wal"));
}

#[test]
fn latest_is_the_newest_head_in_this_directory() {
    let f = tmp("latest");
    let head = |cwd: &str| {
        let cwd = cwd.to_string();
        move |id| Event::Head {
            id,
            harness: "construct".into(),
            version: "0".into(),
            cwd,
            model: "m".into(),
            manifest: serde_json::from_value(serde_json::json!({
                "version": "0", "git_sha": "x", "git_dirty": false, "config_sha256": "", "tools": [],
                "editor": "replace", "model": "m", "router_mode": "local"
            }))
            .unwrap(),
            parent_session: None,
            parent_call_id: None,
            origin: None,
            fork_of: None,
            fork_seq: None,
        }
    };
    let (a, _) = Writer::create(&f, head("/a")).unwrap();
    let (b, _) = Writer::create(&f, head("/b")).unwrap();
    let db = Journal::open(&f).unwrap();
    assert_eq!(db.latest("/a").unwrap(), Some(a.session));
    assert_eq!(db.latest("/b").unwrap(), Some(b.session));
    assert_eq!(db.latest("/c").unwrap(), None);
}

fn test_manifest() -> crate::manifest::Manifest {
    serde_json::from_value(serde_json::json!({
        "version": "0", "git_sha": "x", "git_dirty": false, "config_sha256": "", "tools": [],
        "editor": "replace", "model": "m", "router_mode": "local"
    }))
    .unwrap()
}

#[test]
fn fork_head_is_additive_and_old_readers_ignore_new_fields() {
    let head = fork_head("child".into(), "/a".into(), "m".into(), test_manifest(), "parent".into(), 7);
    let json = serde_json::to_string(&head).unwrap();
    assert!(json.contains("\"fork_of\":\"parent\""), "{json}");
    assert!(json.contains("\"fork_seq\":7"), "{json}");
    assert!(!json.contains("parent_session"), "{json}");
    #[derive(serde::Deserialize)]
    #[serde(tag = "event", rename_all = "snake_case")]
    #[expect(dead_code, reason = "old-reader shape: fields exist only to prove deserialization")]
    enum Old {
        Head {
            id: String,
            harness: String,
            version: String,
            cwd: String,
            model: String,
            manifest: crate::manifest::Manifest,
            #[serde(default)]
            parent_session: Option<String>,
            #[serde(default)]
            parent_call_id: Option<String>,
        },
    }
    let _: Old = serde_json::from_str(&json).unwrap();
    // Legacy JSON without fork fields deserializes with None/None.
    let legacy = serde_json::json!({
        "event": "head", "id": "old", "harness": "construct", "version": "0", "cwd": "/a", "model": "m",
        "manifest": test_manifest()
    });
    match serde_json::from_value::<Event>(legacy).unwrap() {
        Event::Head { fork_of, fork_seq, .. } => assert_eq!((fork_of, fork_seq), (None, None)),
        _ => panic!("expected head"),
    }
}

#[test]
fn chain_rejects_a_fork_cycle() {
    let f = tmp("cycle");
    let db = Journal::open(&f).unwrap();
    db.append("a", &fork_head("a".into(), "/a".into(), "m".into(), test_manifest(), "b".into(), 1)).unwrap();
    db.append("b", &fork_head("b".into(), "/a".into(), "m".into(), test_manifest(), "a".into(), 1)).unwrap();
    assert!(db.chain_strict("a").is_err());
}
