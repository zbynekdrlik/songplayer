//! `sp_program_recorder`: one take of NDI `SP-program` (see the library).
//!
//! Prints one JSON object (`report::Report`). Exit 0: recorded, every slot
//! whole. 1: recorded, with stamp faults. 2: not recorded, `reason` says why.
//! 64: a wrong command line.

use std::process::ExitCode;

use sp_recorder::args::{Args, USAGE};
use sp_recorder::live;

#[cfg_attr(test, mutants::skip)] // the process itself
fn main() -> ExitCode {
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(64);
        }
    };
    live::bound(&args);
    let report = live::run(&args);
    println!("{}", report.json());
    ExitCode::from(report.exit_code())
}
