//! uni-edit-mcp: stateless MCP JSON-RPC stdio server (ADR-0056).

use std::io::{BufRead, Write};

fn main() {
    if std::env::args().skip(1).any(|arg| arg == "--version") {
        println!("uni-edit-mcp {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = uni_edit_typed::handle_line(&line)
            && (stdout.write_all(response.as_bytes()).is_err()
                || stdout.write_all(b"\n").is_err()
                || stdout.flush().is_err())
        {
            break;
        }
    }
    uni_edit_rs::telemetry::session_end();
    uni_edit_rs::telemetry::shutdown();
}
