//! The binary: the sandbox helper re-exec (`construct __sandbox`) and
//! `cli::run`. Everything testable lives in the construct-core library.
mod cli;

use anyhow::Result;
use construct_core::{github, sandbox, sudo, trace};

fn main() -> Result<()> {
    // The sandbox helper and `gh`/`sudo` broker shims must stay single-threaded and do nothing else.
    let argv: Vec<String> = std::env::args().collect();
    if argv.first().is_some_and(|a| github::shim::is_invoked(a)) {
        github::shim::run(&argv[1..]);
    }
    if let Some(a0) = argv.first()
        && sudo::shim::is_invoked(a0)
    {
        sudo::shim::run(a0, &argv[1..]);
    }
    if argv.get(1).map(String::as_str) == Some("__sandbox") {
        sandbox::exec_child(&argv[2..]);
    }
    trace::mark("main");
    crate::cli::run()
}
