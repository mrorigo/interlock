#![no_main]

#[allow(dead_code)]
#[path = "../../crates/interlock-cli/src/main.rs"]
mod cli;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    cli::fuzz_input(data);
});
