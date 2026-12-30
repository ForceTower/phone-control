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
mod ios_wifi;
mod picture;
mod screen;
mod server;

use std::{env, error::Error, process::exit};

use rmcp::{ServiceExt, transport::stdio};
use tokio::signal::unix::{SignalKind, signal};

use crate::server::PhoneControl;

const USAGE: &str = "\
Usage: phone-control [command]

With no command, runs the MCP server. Agents start it this way.

  pair      Let the iPhones and iPads connected by USB be used over Wi-Fi too
  unpair    Forget them again
  help      Show this text";

#[tokio::main]
async fn main() {
    let result = match env::args().nth(1).as_deref() {
        None => run_server().await,
        Some("pair") => pair().await,
        Some("unpair") => unpair(),
        Some("help" | "--help" | "-h") => {
            println!("{USAGE}");
            Ok(())
        }
        Some(unknown) => Err(format!("unknown command \"{unknown}\"\n\n{USAGE}").into()),
    };
    if let Err(error) = result {
        eprintln!("phone-control: {error}");
        exit(1);
    }
    // Reading stdin blocks a thread, which would keep the process alive.
    exit(0)
}

async fn run_server() -> Result<(), Box<dyn Error>> {
    ios_wifi::start_watching();
    let result = tokio::select! {
        result = serve() => result,
        result = stopped() => result.map_err(Into::into),
    };
    ios::finish().await;
    result
}

async fn serve() -> Result<(), Box<dyn Error>> {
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

async fn pair() -> Result<(), Box<dyn Error>> {
    let results = ios::pair_connected().await;
    if results.is_empty() {
        return Err("no iPhone or iPad is connected by USB".into());
    }
    for (name, result) in results {
        match result {
            Ok(()) => println!("{name}: ready for Wi-Fi. You can unplug it."),
            Err(error) => println!("{name}: could not be paired. {error}"),
        }
    }
    println!("\nmacOS may ask to let phone-control, or the app you run agents from, find devices on your network.");
    Ok(())
}

fn unpair() -> Result<(), Box<dyn Error>> {
    let forgotten = ios_wifi::forget_all().map_err(|error| error.to_string())?;
    if forgotten.is_empty() {
        println!("No devices were paired.");
    }
    for name in forgotten {
        println!("{name}: only works over USB again.");
    }
    Ok(())
}
