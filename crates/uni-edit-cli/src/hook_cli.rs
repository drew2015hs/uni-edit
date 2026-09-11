use std::io::{self, Read};
use uni_edit_rs::{UeResult, UniEditError, hook};

pub fn run_hook(rest: &[String]) -> UeResult<u8> {
    if rest.len() != 1 {
        return Err(UniEditError::new(
            "invalid_arguments",
            "__hook requires exactly one hook kind",
        ));
    }
    let mut raw = Vec::new();
    io::stdin().read_to_end(&mut raw).map_err(|error| {
        UniEditError::new(
            "filesystem_error",
            format!("could not read hook input from stdin: {error}"),
        )
    })?;
    let payload = hook::run_hook(&rest[0], &raw)?;
    println!(
        "{}",
        serde_json::to_string(&payload).map_err(|error| {
            UniEditError::new(
                "serialization_error",
                format!("could not serialize native hook response: {error}"),
            )
        })?
    );
    Ok(0)
}
