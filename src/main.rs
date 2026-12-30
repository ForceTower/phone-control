mod android;
mod android_screen;
mod crash;
mod devices;
mod error;
mod ios;
mod ios_accessibility;
mod ios_mirror;
mod ios_panel;
mod ios_screen;
mod picture;
mod screen;
mod server;

use std::process::ExitCode;

use rmcp::{ServiceExt, transport::stdio};
use tokio::signal::unix::{SignalKind, signal};

use crate::server::PhoneControl;

#[tokio::main]
async fn main() -> ExitCode {
    let result = tokio::select! {
        result = serve() => result,
        result = stopped() => result.map_err(Into::into),
    };
    ios::finish().await;
    if let Err(error) = result {
        eprintln!("phone-control: {error}");
        std::process::exit(1);
    }
    // Reading stdin blocks a thread, which would keep the process alive.
    std::process::exit(0)
}

async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    PhoneControl::new().serve(stdio()).await?.waiting().await?;
    Ok(())
}

async fn stopped() -> std::io::Result<()> {
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        _ = terminate.recv() => Ok(()),
    }
}
