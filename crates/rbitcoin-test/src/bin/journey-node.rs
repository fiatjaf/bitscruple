//! The operator CLI, on a fake scruple's chain unless `--slot` asks for a scruple node. Integration tests cannot see
//! `CARGO_BIN_EXE` for the `rbitcoin-node` package, and a workspace `cargo test`
//! may run those tests before that package links its bin.

use rbitcoin_consensus::ChainParams;
use rbitcoin_node::{cli_main, NodeEnv};

fn main() -> std::process::ExitCode {
    let mut env = NodeEnv::from_env().expect("node environment");
    if !std::env::args_os().any(|arg| arg == "--slot") {
        env.test_chain = Some(ChainParams::fake().into());
    }
    cli_main(std::env::args_os(), env)
}
