mod android;
mod android_awake;
mod android_screen;
mod android_wifi;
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
mod storage;

use std::{env, error::Error, process::exit};

use rmcp::{ServiceExt, transport::stdio};
use tokio::signal::unix::{SignalKind, signal};

use crate::server::PhoneControl;

const USAGE: &str = "\
Usage: phone-control [command]

With no command, runs the MCP server. Agents start it this way.

  pair      Let the phones and iPads connected by USB be used over Wi-Fi too
  unpair    Forget them again
  help      Show this text";

#[tokio::main]
async fn main() {
    let result = match env::args().nth(1).as_deref() {
        None => run_server().await,
        Some("pair") => pair().await,
        Some("unpair") => unpair().await,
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
    let (iphones, androids) = tokio::join!(ios::pair_connected(), android::pair_connected());
    if iphones.is_empty() && androids.is_empty() {
        return Err("no phone or iPad is connected by USB".into());
    }
    for (name, result) in iphones.into_iter().chain(androids) {
        match result {
            Ok(()) => println!("{name}: ready for Wi-Fi. You can unplug it."),
            Err(error) => println!("{name}: could not be paired. {error}"),
        }
    }
    println!("\nmacOS may ask to let phone-control, or the app you run agents from, find devices on your network.");
    Ok(())
}

async fn unpair() -> Result<(), Box<dyn Error>> {
    let iphones = ios_wifi::forget_all().map_err(|error| error.to_string())?;
    let androids = android_wifi::forget_all().await.map_err(|error| error.to_string())?;
    if iphones.is_empty() && androids.is_empty() {
        println!("No devices were paired.");
    }
    for name in iphones {
        println!("{name}: only works over USB again.");
    }
    for name in androids {
        println!(
            "{name}: only works over USB again. Wireless debugging was left on; turn it off in the phone's Developer \
             options if you do not need it."
        );
    }
    Ok(())
}
