//! Daemon liveness check for `gpudog health`.

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use crate::common::{complain, connect};

pub(crate) async fn health(socket: &Path) -> ExitCode {
    let mut client = match connect(socket).await {
        Ok(client) => client,
        Err(code) => return code,
    };
    match client.ping().await {
        Ok(()) => {
            // Unlike `println!`, no panic if stdout is closed: the exit
            // status is the answer.
            let _ = writeln!(
                std::io::stdout(),
                "gpudogd is responding on {}",
                socket.display()
            );
            ExitCode::SUCCESS
        }
        Err(error) => complain(error),
    }
}
