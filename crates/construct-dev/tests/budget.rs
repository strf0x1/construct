//! A process's own model budget (`[budget]`, #418): past its ceiling,
//! `construct run` refuses its next model call before sending it and the
//! turn ends with an error that names the ceiling and the config key. The
//! hub's per-peer budget is proven in `peer_llm.rs`.

use crate::common::*;
use serde_json::json;

#[test]
fn a_run_past_its_own_budget_stops_before_the_call_goes_out() {
    let env = Env::new(
        "budget-local",
        json!({ "steps": [
            { "call": "shell", "args": { "command": "echo one > out.txt" } },
            { "text": "never sent" }
        ] }),
    );
    env.config("[router]\nmode = \"local\"\n[learn]\nenabled = false\n[budget]\nwindow = \"10m\"\nrequests = 1\n");
    let out = env.run(&["run", "--json", "write the file"]);
    assert!(!out.status.success(), "the turn must fail: {}", text(&out));
    assert_eq!(env.requests().len(), 1, "the second call never went out");
    assert_eq!(std::fs::read_to_string(env.work.join("out.txt")).unwrap().trim(), "one");
    let errors: Vec<String> = env
        .journal()
        .into_iter()
        .filter(|r| r.ty == "error")
        .filter_map(|r| r.payload["message"].as_str().map(str::to_string))
        .collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].contains("model budget: 1 requests per 10m spent") && errors[0].contains("[budget] in config.toml"),
        "{errors:?}"
    );
}
