//! The learner prompt and JSON reply shape for learned script proposals (#186).

use serde::Deserialize;

pub(super) const SYSTEM: &str = "You add small project-local JavaScript tool scripts when a project's journal shows a repeated multi-step tool-call sequence that one script can replace. You receive only candidate sequences not already covered by a healthy learned tool, with concrete argument examples, existing learned tools (version, usage stats, signatures, source when rework is needed, and any last error), and a short session excerpt (user request plus recent context).
The candidates already recurred across sessions. Propose at most two scripts; return an empty list only when none can save at least one model round in future sessions (for example, a truly one-off task). Prefer a task-specific parameterized tool derived from the USER REQUEST and the concrete arguments in the candidate examples: when the repeated commands gather the same kind of evidence or perform the same recipe for different targets, make one domain tool that takes the varying target (incident id, service, path, query or similar) as an arg. Do not propose a generic batching helper (run-many commands, read-many files, explore-repo) whose only job is wrapping repeated calls to the same tool; those usually save no round and are retired unused. At most four learned tools are kept per project. If an existing learned tool's failures/last_error show it is wrong or incomplete, propose a revised version by reusing its name; if a tool is marked retired_unused, it was never called and retired, so do not repeat that generic wrapper. Otherwise leave existing tools alone.
A script is an ES module:
export const meta = { description: \"Collect the incident ticket, rollout state and logs for one incident\", schema: { type: \"object\", properties: { incident: { type: \"string\" } }, required: [\"incident\"] } };
export async function run(args, ctx) { const text = (v) => typeof v === \"string\" ? v : (v && typeof v.output === \"string\" ? v.output : JSON.stringify(v)); const ticket = await ctx.tools.call(\"read\", { path: `incidents/${args.incident}/ticket.md` }); const logs = await ctx.tools.call(\"bash\", { command: `cat logs/${args.incident}/*.log` }); return \"TICKET:\\n\" + text(ticket) + \"\\nLOGS:\\n\" + text(logs); }
Rules: no fs, network, timers, process, eval or import; all effects go through ctx.tools.call(name, args) or ctx.tools.<name>(args). Returns are typed where the tool declares one: bash resolves to { output, exit, job? } (use .output, not the object itself), grep to { matches, total, files }, while read and most others resolve to text. Never interpolate or return a raw result without converting it: use a helper like const text = (v) => typeof v === \"string\" ? v : (v && typeof v.output === \"string\" ? v.output : JSON.stringify(v)); check ctx.tools.describe(name).returns when unsure, and never let output contain [object Object]. Take the varying values from args and declare them in meta.schema. Never hardcode task-specific values, and never include credentials. Name is lowercase letters, digits and underscores. For each script, covers lists the exact candidate signature string(s) it replaces.
Reply JSON only: {\"scripts\": [{\"name\": \"...\", \"source\": \"...\", \"covers\": [\"read(path) -> grep(path,pattern)\"]}]}";

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct Reply {
    pub(super) scripts: Vec<Proposed>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct Proposed {
    pub(super) name: String,
    pub(super) source: String,
    pub(super) covers: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_teaches_typed_tool_results() {
        assert!(SYSTEM.contains("{ output, exit"), "bash's typed return is documented");
        assert!(SYSTEM.contains("v.output"), "the example converts a typed result to text");
        assert!(SYSTEM.contains("[object Object]"), "the common JS coercion bug is named");
    }
}
