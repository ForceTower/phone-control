use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    net::{SocketAddr, SocketAddrV6},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use idevice::{
    IdeviceService,
    provider::IdeviceProvider,
    remote_pairing::{
        PeerDevice, RemotePairingClient, RemotePairingLockdownService, RpPairingFile, RpPairingSocket,
        connect_tls_psk_tunnel_native,
    },
    rsd::RsdHandshake,
    tcp::{adapter::Adapter, handle::AdapterHandle},
};
use mdns_sd::{ResolvedService, ScopedIp, ServiceDaemon, ServiceEvent};
use plist::{Dictionary, Value};
use tokio::{
    net::{TcpStream, lookup_host},
    sync::Notify,
    task::JoinSet,
    time::{Instant, sleep, timeout},
};

use crate::{
    error::{Error, Result},
    storage::{create_private, folder},
};

const HOST: &str = "phone-control";
const SERVICE: &str = "_remotepairing._tcp.local.";
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(5);
const LIST_PATIENCE: Duration = Duration::from_secs(1);
const CONNECT_PATIENCE: Duration = Duration::from_secs(15);
const SEARCH_PAUSE: Duration = Duration::from_secs(1);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const LARGEST_SEGMENT: usize = 8192;
const PACKET_HEADERS: usize = 60;

static WATCH: LazyLock<Watch> = LazyLock::new(Watch::start);

pub struct Pairing {
    pub udid: String,
    pub name: String,
    keys: RpPairingFile,
}

struct Watch {
    started: Instant,
    sightings: Arc<Mutex<Sightings>>,
    search_again: Arc<Notify>,
}

type Sightings = HashMap<String, Sighting>;

struct Sighting {
    identifier: String,
    tag: String,
    name: (String, u16),
    addresses: HashSet<SocketAddr>,
}

pub fn pairings() -> Vec<Pairing> {
    folder().map(|folder| read_pairings(&folder)).unwrap_or_default()
}

// Only called once a device is paired: searching the network makes macOS ask the user for permission.
pub fn start_watching() {
    if !pairings().is_empty() {
        LazyLock::force(&WATCH);
    }
}

pub async fn pair(udid: &str, name: &str, provider: &dyn IdeviceProvider) -> Result<()> {
    let folder = folder().ok_or_else(|| Error::Phone("The home folder could not be found.".into()))?;
    let mut client = RemotePairingLockdownService::connect(provider).await?.into_client(HOST)?;
    let mut keys = RpPairingFile::generate(&computer_id(&folder)?);
    // The cable is already trusted, so the device never asks for this code.
    client.connect(&mut keys, async || "000000".into()).await?;
    Ok(write_pairing(&folder, &Pairing { udid: udid.into(), name: name.into(), keys })?)
}

pub fn forget_all() -> Result<Vec<String>> {
    let Some(folder) = folder() else { return Ok(Vec::new()) };
    let mut forgotten = Vec::new();
    for pairing in read_pairings(&folder) {
        fs::remove_file(pairing_path(&folder, &pairing.udid))?;
        forgotten.push(pairing.name);
    }
    Ok(forgotten)
}

impl Pairing {
    pub async fn is_reachable(&self) -> bool {
        self.reach(LIST_PATIENCE).await.is_some()
    }

    pub async fn connect(mut self) -> Result<(AdapterHandle, RsdHandshake)> {
        let (stream, mut address) = self.reach(CONNECT_PATIENCE).await.ok_or_else(|| {
            Error::Phone(format!(
                "{} is not connected by USB and was not found on Wi-Fi. Check that it is awake and on the same network.",
                self.name
            ))
        })?;
        let mut client = RemotePairingClient::new(RpPairingSocket::new(stream), HOST);
        client.attempt_pair_verify().await?;
        client.validate_pairing(&mut self.keys).await.map_err(|_| {
            Error::Phone(format!(
                "{} no longer accepts this computer over Wi-Fi. Connect it by USB and run phone-control pair.",
                self.name
            ))
        })?;
        address.set_port(client.create_tcp_listener().await?);
        let stream = TcpStream::connect(address).await?;
        let tunnel = connect_tls_psk_tunnel_native(stream, client.encryption_key()).await?;
        let info = tunnel.info.clone();
        let unreadable = |_| Error::Connection("it gave an unreadable tunnel address".into());
        let (ours, theirs) =
            (info.client_address.parse().map_err(unreadable)?, info.server_address.parse().map_err(unreadable)?);
        let mut adapter = Adapter::new(Box::new(tunnel.into_inner()), ours, theirs);
        adapter.set_mss(usize::from(info.mtu).min(LARGEST_SEGMENT) - PACKET_HEADERS);
        let mut adapter = adapter.to_async_handle();
        let rsd = RsdHandshake::new(adapter.connect(info.server_rsd_port).await?).await?;
        Ok((adapter, rsd))
    }

    async fn reach(&self, patience: Duration) -> Option<(TcpStream, SocketAddr)> {
        let deadline = (WATCH.started + DISCOVERY_TIMEOUT).max(Instant::now() + patience);
        loop {
            let (names, addresses) = self.whereabouts(&WATCH.sightings.lock().expect("not poisoned"));
            let mut attempts = JoinSet::new();
            attempts.spawn(connect_to_any(addresses));
            // After unplugging, macOS often knows the phone's new address well before our own search does.
            for name in names {
                attempts.spawn(connect_by_name(name));
            }
            if let Some(reached) = first_success(attempts).await {
                return Some(reached);
            }
            if Instant::now() >= deadline {
                return None;
            }
            WATCH.search_again.notify_one();
            sleep(SEARCH_PAUSE).await;
        }
    }

    fn whereabouts(&self, sightings: &Sightings) -> (HashSet<(String, u16)>, HashSet<SocketAddr>) {
        let key = self.keys.alt_irk().unwrap_or_default();
        let is_ours = |seen: &&Sighting| PeerDevice::validate_auth_tag(key, &seen.identifier, &seen.tag);
        let ours: Vec<_> = sightings.values().filter(is_ours).collect();
        let addresses = ours.iter().flat_map(|seen| seen.addresses.iter().copied()).collect();
        (ours.iter().map(|seen| seen.name.clone()).collect(), addresses)
    }
}

impl Watch {
    fn start() -> Self {
        let watch = Self { started: Instant::now(), sightings: Arc::default(), search_again: Arc::default() };
        let (sightings, search_again) = (watch.sightings.clone(), watch.search_again.clone());
        tokio::spawn(async move {
            let Ok(daemon) = ServiceDaemon::new() else { return };
            let Ok(mut events) = daemon.browse(SERVICE) else { return };
            loop {
                tokio::select! {
                    event = events.recv_async() => match event {
                        // Removals are ignored: a sleeping phone stops announcing itself but can still be reached.
                        Ok(ServiceEvent::ServiceResolved(service)) => {
                            note(&mut sightings.lock().expect("not poisoned"), &service.fullname, Sighting::new(&service));
                        }
                        Ok(_) => {}
                        Err(_) => search_again.notified().await,
                    },
                    // A running search asks less and less often, so a phone that just moved to Wi-Fi needs a new one.
                    () = search_again.notified() => {
                        let _ = daemon.stop_browse(SERVICE);
                        let Ok(restarted) = daemon.browse(SERVICE) else { return };
                        events = restarted;
                    }
                }
            }
        });
        watch
    }
}

// Each announcement may only cover the cable or the Wi-Fi, so keep what earlier ones said.
fn note(sightings: &mut Sightings, name: &str, mut sighting: Sighting) {
    if let Some(earlier) = sightings.remove(name) {
        sighting.addresses.extend(earlier.addresses);
    }
    sightings.insert(name.into(), sighting);
}

impl Sighting {
    fn new(service: &ResolvedService) -> Self {
        let property = |key| service.txt_properties.get_property_val_str(key).unwrap_or_default().to_owned();
        let address = |address: &ScopedIp| match address {
            ScopedIp::V4(address) => Some(SocketAddr::new((*address.addr()).into(), service.port)),
            ScopedIp::V6(address) => {
                Some(SocketAddrV6::new(*address.addr(), service.port, 0, address.scope_id().index).into())
            }
            _ => None,
        };
        Self {
            identifier: property("identifier"),
            tag: property("authTag"),
            name: (service.host.trim_end_matches('.').to_owned(), service.port),
            addresses: service.addresses.iter().filter_map(address).collect(),
        }
    }
}

async fn connect_by_name(name: (String, u16)) -> Option<(TcpStream, SocketAddr)> {
    let addresses = timeout(CONNECT_TIMEOUT, lookup_host(name)).await.ok()?.ok()?.collect();
    connect_to_any(addresses).await
}

// Some addresses belong to the unplugged cable and never answer, so try them all at once.
async fn connect_to_any(addresses: HashSet<SocketAddr>) -> Option<(TcpStream, SocketAddr)> {
    let mut attempts = JoinSet::new();
    for address in addresses {
        attempts.spawn(async move {
            let stream = timeout(CONNECT_TIMEOUT, TcpStream::connect(address)).await.ok()?.ok()?;
            Some((stream, address))
        });
    }
    first_success(attempts).await
}

async fn first_success<T: 'static>(mut attempts: JoinSet<Option<T>>) -> Option<T> {
    while let Some(attempt) = attempts.join_next().await {
        if let Ok(Some(success)) = attempt {
            return Some(success);
        }
    }
    None
}

// A device keeps one key per computer id, so two computers with the same id would lock each other out.
fn computer_id(folder: &Path) -> std::io::Result<String> {
    let path = folder.join("computer-id");
    if let Ok(saved) = fs::read_to_string(&path)
        && !saved.trim().is_empty()
    {
        return Ok(saved.trim().into());
    }
    let id = format!("{HOST}-{}", uuid::Uuid::new_v4());
    create_private(folder)?;
    fs::write(path, &id)?;
    Ok(id)
}

fn pairing_path(folder: &Path, udid: &str) -> PathBuf {
    folder.join(format!("{udid}.plist"))
}

fn read_pairings(folder: &Path) -> Vec<Pairing> {
    let files = fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
    let mut pairings: Vec<_> = files.filter_map(|path| read_pairing(&path)).collect();
    pairings.sort_by(|first, second| first.udid.cmp(&second.udid));
    pairings
}

fn read_pairing(path: &Path) -> Option<Pairing> {
    let saved = Value::from_file(path).ok()?.into_dictionary()?;
    Some(Pairing {
        udid: saved.get("udid")?.as_string()?.into(),
        name: saved.get("name")?.as_string()?.into(),
        keys: RpPairingFile::from_bytes(saved.get("keys")?.as_data()?).ok()?,
    })
}

fn write_pairing(folder: &Path, pairing: &Pairing) -> std::io::Result<()> {
    let saved: Dictionary = [
        ("udid".to_owned(), Value::String(pairing.udid.clone())),
        ("name".to_owned(), Value::String(pairing.name.clone())),
        ("keys".to_owned(), Value::Data(pairing.keys.to_bytes())),
    ]
    .into_iter()
    .collect();
    let mut contents = Vec::new();
    Value::Dictionary(saved).to_writer_xml(&mut contents).map_err(std::io::Error::other)?;

    // Whoever has these keys can control the device over Wi-Fi.
    create_private(folder)?;
    let path = pairing_path(folder, &pairing.udid);
    let _ = fs::remove_file(&path);
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?.write_all(&contents)
}

#[cfg(test)]
mod tests {
    use std::{env, os::unix::fs::PermissionsExt};

    use base64::{Engine, prelude::BASE64_STANDARD};
    use idevice::remote_pairing::compute_auth_tag;

    use super::*;

    const KEY: [u8; 16] = [7; 16];

    fn pairing() -> Pairing {
        let mut keys = RpPairingFile::generate(HOST);
        keys.alt_irk = Some(KEY.to_vec());
        Pairing { udid: "0000-1".into(), name: "Test iPhone".into(), keys }
    }

    fn address(port: u16) -> SocketAddr {
        ([10, 0, 0, 1], port).into()
    }

    fn sighting(key: [u8; 16], port: u16) -> Sighting {
        let tag = BASE64_STANDARD.encode(compute_auth_tag(&key, "service"));
        let name = ("phone.local".into(), port);
        Sighting { identifier: "service".into(), tag, name, addresses: HashSet::from([address(port)]) }
    }

    fn temporary_folder() -> PathBuf {
        env::temp_dir().join(format!("phone-control-test-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn each_computer_keeps_its_own_id() {
        let folders = [temporary_folder(), temporary_folder()];
        let [first, again, other] = [0, 0, 1].map(|at| computer_id(&folders[at]).unwrap());
        for folder in folders {
            fs::remove_dir_all(folder).unwrap();
        }
        assert_eq!(first, again);
        assert_ne!(first, other);
        assert_ne!(RpPairingFile::generate(&first).identifier, RpPairingFile::generate(&other).identifier);
    }

    #[test]
    fn keys_are_kept_private_and_can_be_read_back() {
        let folder = temporary_folder();
        write_pairing(&folder, &pairing()).unwrap();
        write_pairing(&folder, &pairing()).unwrap();

        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&folder), mode(&pairing_path(&folder, "0000-1"))), (0o700, 0o600));
        let saved = read_pairings(&folder);
        fs::remove_dir_all(&folder).unwrap();
        let [saved] = &saved[..] else { panic!("expected one pairing") };
        assert_eq!((saved.udid.as_str(), saved.name.as_str()), ("0000-1", "Test iPhone"));
        assert_eq!(saved.keys.alt_irk(), Some(&KEY[..]));
    }

    #[test]
    fn remembers_every_address_of_this_device_only() {
        let mut sightings = Sightings::new();
        note(&mut sightings, "phone", sighting(KEY, 1));
        note(&mut sightings, "phone", sighting(KEY, 2));
        note(&mut sightings, "phone renamed", sighting(KEY, 3));
        note(&mut sightings, "someone else", sighting([8; 16], 4));
        let (names, addresses) = pairing().whereabouts(&sightings);
        assert_eq!(names, HashSet::from([2, 3].map(|port| ("phone.local".into(), port))));
        assert_eq!(addresses, HashSet::from([1, 2, 3].map(address)));
    }
}
