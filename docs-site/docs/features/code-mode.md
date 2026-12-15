---
title: Code mode
---

# Code mode

Suppose a workspace has dozens of packages and you only need the ones missing a test script. Code mode lets the model write a short JavaScript program to inspect the files and return just those names.

Try it for one session with the full build.

```sh
CONSTRUCT_TOOLS_CODEMODE=on construct
```

> Use code mode to check each packages/*/package.json for a test script. Return the paths missing one and list any files you couldn’t parse.

Look for a `codemode` call with file operations underneath it. The model receives the program’s answer in one round. You can still inspect individual operations in the transcript.

The program is a tool script with no file and no state. Each call compiles the code into the same confined QuickJS runtime that wake scripts and tool scripts use, and is served by the same host bridge. Every call it makes goes through the session's catalog, sandbox, permission prompts and journal, exactly as a tool script's would. QuickJS is not linked into `construct-core`, so code mode exists only in a build with the `script` feature. The default `full` build has it; a `lean` build does not, and the `[tools.codemode]` table has no effect there.

## The three modes

`[tools.codemode] mode` takes one of three values, and the default is `"off"`:

| Value | What the model sees |
|---|---|
| `"off"` | No `codemode` tool at all. The catalog is unchanged and the golden snapshots stay the same. |
| `"on"` | `codemode` in the core group beside the other tools, from the first request. |
| `"only"` | `codemode` in place of every tool a program may call. The model reaches those tools only from a program. |

Any other value fails the catalog build with a message naming the accepted values. `CONSTRUCT_TOOLS_CODEMODE` sets the same key for one run.

In `only` mode the tool declares that it fronts the others. The agent's tool list leaves the fronted tools out and asks `codemode` for a definition built over theirs. A direct call to a fronted tool is refused with code `fronted` and a message to call it from the program. `enable_tools` stays a direct tool, since it is not something a program may call, and it is how the model switches on a group it has not yet enabled.

## What the model reads in only mode

The model sees `codemode` alone, with the fronted tools written as TypeScript signatures. Each signature carries the tool's whole description, every field's description and which fields are required, so hiding the tool definition loses nothing the model would have read:

```ts
interface Tools {
  /** Read a file. ... */
  read(args: { path: string; offset?: number; limit?: number }): Promise<string>;
  /** Run a shell command under the sandbox. ... */
  bash(args: { command: string; timeout?: number }): Promise<{ output: string; exit?: number }>;
}
```

A tool that declares a return shape resolves to `Promise<T>` of that shape. Any other tool resolves to `Promise<string>` of its text. Only the groups already switched on are written, so a group the model enables later joins the signatures on the next request.

In `on` mode the tools are in the request as usual, and the `codemode` description adds a short block naming which tools give a program a value rather than text.

## How a program runs

`code` is the body of an async function, so `await` and `return` work at the top level. A tool call is either a method or an explicit call:

```js
const [a, b] = await Promise.all([
  tools.read({ path: "src/main.rs" }),
  tools.call("read", { path: "src/lib.rs" }),
]);
return a.length + b.length;
```

A call returns a promise immediately. Starting calls before awaiting them lets them run at the same time. Read-only tools run together. A tool that changes things runs alone, after every call started before it, and later calls wait for it. At most 8 child calls run at once (`PARALLEL_MAX`), and further calls wait their turn. The program is not returned until every call it made has ended, whether or not it awaited them. Child ids are `<call>.<n>` in the order the program asked for them, whatever order they finish in.

A call resolves to what the tool gives a program: a value where its type says so, otherwise its text output as a string. A failed call rejects with a `ToolCallError` carrying `code` and a message, so `Promise.allSettled` can keep the rest when one fails. A `bash` command that runs and exits non-zero does not reject: it resolves to `{ output, exit }` with its exit code.

`tools.list()` names the tools the program can call, and `tools.describe(name)` gives one's schema, plus `returns` when it gives a value. The program returns a string or any JSON value; do not stringify it. `console.log` and the other console methods add lines after the result, at most 20 lines of 500 bytes each.

The answer reaches the model as the return value, then `console:` and its lines. Over the session's output cap, the head and tail stay in context and the whole answer is written to a file the model can read. A program that fails reports what it printed first, and says that the calls it made before the failure did run; none is replayed.

## Limits and safety

The program runs with 64 MiB of memory and 10 seconds of its own running time. Time spent inside tool calls is not counted against that clock. One program may make 64 tool calls. There is no `fs`, network, timers, `require` or `import`: everything goes through the tools, and each call still asks for permission as it would when called directly. The program itself has no filesystem access, so it cannot read or write anything that the tools could not.

Because every child call goes through `Catalog::call_with` under the model's call, each is journaled as a `child_tool` row under the `codemode` call. A cancelled turn stops the program at its next instruction.

## Config and verify

```toml
[tools.codemode]
# "off" (the default), "on" or "only".
mode = "on"
```

`construct manifest` builds the catalog from the effective config and prints its tool names, so the mode shows up there:

```sh
CONSTRUCT_TOOLS_CODEMODE=on construct manifest | grep '"codemode"'
```

With the default `mode = "off"` the same command finds nothing, because the tool is not in the catalog. `construct config` prints the effective `[tools.codemode]` table, including a value that came from the environment rather than the file.
