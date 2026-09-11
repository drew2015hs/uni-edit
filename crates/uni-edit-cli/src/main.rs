use std::process::ExitCode;

use uni_edit_cli::entry::{dispatch, emit_cli_error};

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match dispatch(&argv) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            emit_cli_error(&error, &argv);
            ExitCode::from(1)
        }
    }
}
