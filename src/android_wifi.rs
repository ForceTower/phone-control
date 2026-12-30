use std::{collections::BTreeMap, fs, process::Stdio, time::Duration};

use plist::{Dictionary, Value};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::TcpStream,
    process::Command,
    time::{Instant, sleep, timeout},
};

use crate::{
    android::{adb, attached},
    error::{Error, Result},
    storage::{create_private, folder},
};

const SERVICE: &str = "_adb-tls-connect._tcp";
const PAIRED: &str = "android.plist";
const FIND_TIMEOUT: Duration = Duration::from_secs(2);
const REACH_TIMEOUT: Duration = Duration::from_secs(1);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const HEALTH_TIMEOUT: Duration = Duration::from_secs(3);
const SEARCH_PAUSE: Duration = Duration::from_millis(500);

pub fn paired() -> BTreeMap<String, String> {
    let saved = folder().and_then(|folder| Value::from_file(folder.join(PAIRED)).ok()).and_then(Value::into_dictionary);
    let names = saved.into_iter().flatten().filter_map(|(serial, name)| Some((serial, name.into_string()?)));
    names.collect()
}

pub fn remember(serial: &str, name: &str) -> Result<()> {
    let folder = folder().ok_or_else(|| Error::Phone("The home folder could not be found.".into()))?;
    let mut phones = paired();
    phones.insert(serial.into(), name.into());
    let phones: Dictionary = phones.into_iter().map(|(serial, name)| (serial, Value::String(name))).collect();
    create_private(&folder)?;
    Value::Dictionary(phones)
        .to_file_xml(folder.join(PAIRED))
        .map_err(|error| Error::Phone(format!("The phone could not be remembered: {error}")))
}

pub async fn forget_all() -> Result<Vec<String>> {
    let phones = paired();
    if let Some(folder) = folder().filter(|_| !phones.is_empty()) {
        fs::remove_file(folder.join(PAIRED))?;
    }
    for serial in phones.keys() {
        if let Some(address) = find(serial).await {
            disconnect(&address).await;
        }
    }
    Ok(phones.into_values().collect())
}

pub async fn is_reachable(address: &str) -> bool {
    matches!(timeout(REACH_TIMEOUT, TcpStream::connect(address)).await, Ok(Ok(_)))
}

pub async fn connect(serial: &str, patience: Duration) -> Option<String> {
    let deadline = Instant::now() + patience;
    loop {
        for phone in attached().await.unwrap_or_default() {
            if phone.is_ready && serial_of(&phone.id) == Some(serial) && answers(&phone.id).await {
                return Some(phone.id);
            }
        }
        if let Some(address) = find(serial).await {
            let _ = timeout(CONNECT_TIMEOUT, adb(&["connect", &address], &[])).await;
            if answers(&address).await {
                return Some(address);
            }
            // adb can keep a dead connection open, and refuses a new one until it is closed.
            disconnect(&address).await;
        }
        if Instant::now() >= deadline {
            return None;
        }
        sleep(SEARCH_PAUSE).await;
    }
}

pub async fn disconnect(transport: &str) {
    let _ = adb(&["disconnect", transport], &[]).await;
}

pub fn is_address(transport: &str) -> bool {
    transport.contains(".local:")
}

pub fn serial_of(transport: &str) -> Option<&str> {
    let name = transport.strip_suffix(SERVICE)?.strip_suffix('.')?;
    Some(name.strip_prefix("adb-")?.rsplit_once('-')?.0)
}

// adb has its own search, but it often loses phones for many seconds while macOS still knows where they are.
pub async fn find(serial: &str) -> Option<String> {
    let mut search = Command::new("/usr/bin/dns-sd")
        .args(["-Z", SERVICE, "local"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut lines = BufReader::new(search.stdout.take()?).lines();
    let address = async {
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(address) = parse_record(&line, serial) {
                return Some(address);
            }
        }
        None
    };
    timeout(FIND_TIMEOUT, address).await.ok().flatten()
}

async fn answers(transport: &str) -> bool {
    matches!(timeout(HEALTH_TIMEOUT, adb(&["-s", transport, "shell", "true"], &[])).await, Ok(Ok(_)))
}

fn parse_record(line: &str, serial: &str) -> Option<String> {
    let [name, "SRV", _, _, port, host, ..] = line.split_whitespace().collect::<Vec<_>>()[..] else { return None };
    (serial_of(name) == Some(serial)).then(|| format!("{}:{port}", host.trim_end_matches('.')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_phone_among_the_records() {
        let records = [
            "; In the list of services below, the SRV records will typically reference dot-local names.",
            "_adb-tls-connect._tcp                  PTR     adb-SERIAL-bbbbbb._adb-tls-connect._tcp",
            "adb-OTHER-aaaaaa._adb-tls-connect._tcp SRV     0 0 1000 Android_A.local. ; Replace",
            "adb-SERIAL-bbbbbb._adb-tls-connect._tcp SRV     0 0 2000 Android_B.local. ; Replace",
        ];
        let find = |serial| records.iter().find_map(|line| parse_record(line, serial));
        assert_eq!(find("SERIAL").as_deref(), Some("Android_B.local:2000"));
        assert_eq!(find("SER"), None);
    }

    #[test]
    fn tells_wireless_connections_from_others() {
        assert_eq!(serial_of("adb-AB-12-cccccc._adb-tls-connect._tcp"), Some("AB-12"));
        for other in ["SERIAL", "emulator-5554", "10.0.0.2:5555"] {
            assert_eq!(serial_of(other), None);
        }
    }
}
