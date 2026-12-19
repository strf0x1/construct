//! The crate's one integration-test binary: every contract test in this
//! directory is a module here. `autotests = false` means a new file is not
//! run until it is listed; the `docs` gate in `cargo xtask check` fails until
//! it is. Filter with `cargo test -p construct-script --test it <file>::`.

#[path = "code_mode.rs"]
mod code_mode;
#[path = "learned_tools.rs"]
mod learned_tools;
#[path = "parallel_calls.rs"]
mod parallel_calls;
#[path = "tool_scripts.rs"]
mod tool_scripts;
#[path = "wake_scripts.rs"]
mod wake_scripts;
