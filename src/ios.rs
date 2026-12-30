use std::{
    borrow::Cow,
    collections::HashMap,
    io::Cursor,
    pin::Pin,
    sync::{Arc, LazyLock},
    time::Duration,
};

use idevice::{
    IdeviceError, IdeviceService, ReadWrite, RsdService,
    core_device::{
        AppServiceClient, ButtonState, CoreDeviceServiceClient, DigitizerEdge, DigitizerEventType, DigitizerTarget,
        ImageFormat, IndigoHidClient, KeyboardUsage, MainKeyboardError, MainKeyboardService, PasteboardServiceClient,
        ScreenCaptureServiceClient, UniversalHidServiceClient,
    },
    core_device_proxy::CoreDeviceProxy,
    crashreportcopymobile::CrashReportCopyMobileClient,
    provider::{IdeviceProvider, UsbmuxdProvider},
    rsd::RsdHandshake,
    tcp::handle::AdapterHandle,
    usbmuxd::{UsbmuxdAddr, UsbmuxdConnection, UsbmuxdDevice},
};
use plist::{Dictionary, Value};
use regex::Regex;
use tokio::{
    sync::Mutex,
    task::JoinSet,
    time::{sleep, timeout},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use crate::{
    crash::describe_report,
    error::{Error, Result},
    ios_accessibility::Accessibility,
    ios_mirror::Mirror,
    ios_panel::Panel,
    ios_wifi,
    picture::scaled_jpeg,
    screen::{Direction, Screen},
};

const BROWSER: &str = "com.apple.mobilesafari";
const CLIPBOARD: &str = "general";

const CONSUMER_PAGE: u64 = 0x0C;
const BUTTONS: [(&str, u64); 4] = [("home", 0x40), ("lock", 0x30), ("volume_up", 0xE9), ("volume_down", 0xEA)];
const BUTTON_HOLD: Duration = Duration::from_millis(50);

const KEY_A: u16 = 0x04;
const KEY_V: u16 = 0x19;
const KEY_RETURN: u16 = 0x28;
const KEY_BACKSPACE: u16 = 0x2A;
const KEY_COMMAND: u16 = 0xE3;
const KEY_PAUSE: Duration = Duration::from_millis(50);
const KEYBOARD_SETTLE: Duration = Duration::from_millis(300);

const DRAG_STEPS: u32 = 20;
const SCROLL_DURATION: Duration = Duration::from_millis(400);
const MULTI_TAP_GAP: Duration = Duration::from_millis(100);
const TOUCHSCREEN_SETTLE: Duration = Duration::from_millis(500);
// Closing the touch service at once can drop the last touch.
const TOUCH_DELIVERY: Duration = Duration::from_millis(100);

const OPERATION_TIMEOUT: Duration = Duration::from_secs(40);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);
const SETTLE_AFTER_INPUT: Duration = Duration::from_millis(600);
const PASTE_SETTLE: Duration = Duration::from_millis(500);
const READ_PATIENCE: Duration = Duration::from_secs(6);
const SECOND_READ_PATIENCE: Duration = Duration::from_secs(9);
const LAUNCH_READS: usize = 2;
const CRASH_REPORT_TIMEOUT: Duration = Duration::from_secs(5);
const CRASH_REPORT_PAUSE: Duration = Duration::from_millis(500);

static STOPPING: LazyLock<CancellationToken> = LazyLock::new(CancellationToken::new);
static OPERATIONS: LazyLock<TaskTracker> = LazyLock::new(TaskTracker::new);

type Stream = Box<dyn ReadWrite>;
type Operation<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

pub struct IPhone {
    udid: String,
    connection: Arc<Mutex<Option<Connection>>>,
}

pub async fn list() -> Vec<(String, String)> {
    let mut found = Vec::new();
    for device in devices_on_usb().await {
        found.push((device.udid.clone(), name_on_usb(&device).await));
    }
    let mut searches = JoinSet::new();
    for pairing in ios_wifi::pairings() {
        if !found.iter().any(|(udid, _)| *udid == pairing.udid) {
            searches.spawn(async move {
                let reachable = pairing.is_reachable().await;
                reachable.then(|| (pairing.udid, format!("{}, on Wi-Fi", pairing.name)))
            });
        }
    }
    found.extend(searches.join_all().await.into_iter().flatten());
    found
}

pub async fn pair_connected() -> Vec<(String, Result<()>)> {
    let mut results = Vec::new();
    for device in devices_on_usb().await {
        let name = name_on_usb(&device).await;
        let result = ios_wifi::pair(&device.udid, &name, &provider(&device)).await;
        results.push((name, result));
    }
    results
}

async fn devices_on_usb() -> Vec<UsbmuxdDevice> {
    let Ok(mut usbmuxd) = UsbmuxdConnection::default().await else { return Vec::new() };
    let mut devices = usbmuxd.get_devices().await.unwrap_or_default();
    devices.retain(|device| device.connection_type == idevice::usbmuxd::Connection::Usb);
    devices
}

async fn name_on_usb(device: &UsbmuxdDevice) -> String {
    let name = timeout(HEALTH_TIMEOUT, describe(&provider(device))).await;
    name.ok().flatten().unwrap_or_else(|| "iPhone or iPad".into())
}

fn provider(device: &UsbmuxdDevice) -> UsbmuxdProvider {
    device.to_provider(UsbmuxdAddr::default(), "phone-control")
}

async fn describe(provider: &dyn IdeviceProvider) -> Option<String> {
    let mut lockdown = idevice::lockdown::LockdownClient::connect(provider).await.ok()?;
    let name = lockdown.get_value(Some("DeviceName"), None).await.ok()?;
    let version = lockdown.get_value(Some("ProductVersion"), None).await.ok()?;
    Some(format!("{}, iOS {}", name.as_string()?, version.as_string()?))
}

pub async fn finish() {
    // Exiting mid-gesture would leave a finger down, and mid-read would leave the phone stuttering.
    STOPPING.cancel();
    OPERATIONS.close();
    let _ = timeout(SHUTDOWN_TIMEOUT, OPERATIONS.wait()).await;
}

impl IPhone {
    pub fn new(udid: String) -> Self {
        Self { udid, connection: Arc::default() }
    }

    pub async fn read_screen(&self) -> Result<Screen> {
        self.run(|phone| Box::pin(phone.read_screen())).await
    }

    pub async fn screenshot(&self) -> Result<Vec<u8>> {
        let (png, scale) = self
            .run(|phone| {
                Box::pin(async {
                    let mut capture: ScreenCaptureServiceClient<Stream> = phone.service().await?;
                    let png = capture.take_screenshot(None, ImageFormat::Png).await?;
                    Ok((png, phone.panel().await?.scale))
                })
            })
            .await?;
        scaled_jpeg(&png, scale)
    }

    pub async fn tap(&self, target: String, hold: Duration, times: u32) -> Result<Screen> {
        self.run(move |phone| {
            Box::pin(async move {
                let point = phone.read_screen().await?.pick(&target)?.point;
                phone.tap(point, hold, times).await?;
                phone.settled_screen().await
            })
        })
        .await
    }

    pub async fn tap_point(&self, point: (f64, f64), hold: Duration, times: u32) -> Result<Screen> {
        self.run(move |phone| {
            Box::pin(async move {
                phone.tap(point, hold, times).await?;
                phone.settled_screen().await
            })
        })
        .await
    }

    pub async fn drag(&self, from: (f64, f64), to: (f64, f64), duration: Duration) -> Result<Screen> {
        self.run(move |phone| {
            Box::pin(async move {
                let panel = phone.panel().await?;
                phone.drag(panel, from, to, duration).await?;
                phone.settled_screen().await
            })
        })
        .await
    }

    pub async fn scroll(&self, direction: Direction) -> Result<Screen> {
        self.run(move |phone| {
            Box::pin(async move {
                let panel = phone.panel().await?;
                let on_screen = |(x, y): (f64, f64)| (x * panel.width, y * panel.height);
                let (from, to) = direction.stroke_fractions();
                phone.drag(panel, on_screen(from), on_screen(to), SCROLL_DURATION).await?;
                phone.settled_screen().await
            })
        })
        .await
    }

    pub async fn type_text(&self, text: String, replace: bool, submit: bool) -> Result<Screen> {
        self.run(move |phone| {
            Box::pin(async move {
                let mirror = Mirror::open(phone.service().await?, &phone.adapter).await?;
                let typed = phone.type_text(&text, replace, submit).await;
                mirror.close().await;
                typed?;
                phone.settled_screen().await
            })
        })
        .await
    }

    pub async fn press_button(&self, name: &str) -> Result<()> {
        let Some(&(_, usage)) = BUTTONS.iter().find(|(button, _)| *button == name) else {
            return Err(Error::Phone(format!("An iPhone has no {name} button. Tap the on-screen one instead.")));
        };
        self.run(move |phone| {
            Box::pin(async move {
                let mut hid: IndigoHidClient<Stream> = phone.service().await?;
                hid.send_button(CONSUMER_PAGE, usage, ButtonState::Down).await?;
                sleep(BUTTON_HOLD).await;
                hid.send_button(CONSUMER_PAGE, usage, ButtonState::Up).await?;
                sleep(TOUCH_DELIVERY).await;
                Ok(())
            })
        })
        .await
    }

    pub async fn launch_app(
        &self,
        app: String,
        restart: bool,
        options: HashMap<String, String>,
        arguments: Vec<String>,
    ) -> Result<Screen> {
        self.run(move |phone| {
            Box::pin(async move {
                // A running app never sees new options, so they need a fresh start.
                let restart = restart || !options.is_empty() || !arguments.is_empty();
                let pid = phone.launch(&app, restart, options, arguments, None).await?;
                let screen = phone.launched_screen(pid, &app, |_| false).await?;
                screen.map_err(|screen| {
                    Error::Phone(format!(
                        "{app} was started but is not in front. The device may be locked, or something else is on \
                         top. The screen now:\n{screen}"
                    ))
                })
            })
        })
        .await
    }

    pub async fn open_link(&self, link: String, app: Option<String>) -> Result<Screen> {
        self.run(move |phone| {
            Box::pin(async move {
                let app = app.as_deref().unwrap_or(BROWSER);
                let pid = phone.launch(app, false, HashMap::new(), Vec::new(), Some(link)).await?;
                // The link may hand over to another app, but a system screen means it did not open.
                let screen = phone.launched_screen(pid, app, |screen| !screen.app.is_empty()).await?;
                screen.map_err(|screen| {
                    Error::Phone(format!(
                        "The link did not open. The device may be locked, or asking for confirmation. \
                         The screen now:\n{screen}"
                    ))
                })
            })
        })
        .await
    }

    pub async fn list_apps(&self) -> Result<Vec<(String, String)>> {
        self.run(|phone| {
            Box::pin(async {
                let mut apps: AppServiceClient<Stream> = phone.service().await?;
                let found = apps.list_apps(true, true, false, false, true).await?;
                Ok(found.into_iter().map(|app| (app.bundle_identifier, app.name)).collect())
            })
        })
        .await
    }

    async fn run<T, F>(&self, operation: F) -> Result<T>
    where
        T: Send + 'static,
        F: for<'a> FnOnce(&'a mut Connection) -> Operation<'a, T> + Send + 'static,
    {
        let (udid, connection) = (self.udid.clone(), self.connection.clone());
        // A client that cancels a request must not interrupt a gesture or the accessibility goodbye.
        let task = OPERATIONS.spawn(async move {
            let mut connection = connection.lock().await;
            if let Some(open) = connection.as_mut() {
                let is_healthy = matches!(timeout(HEALTH_TIMEOUT, open.panel()).await, Ok(Ok(_)));
                let is_plugged_in_again =
                    open.is_wireless && devices_on_usb().await.iter().any(|device| device.udid == udid);
                if !is_healthy || is_plugged_in_again {
                    *connection = None;
                }
            }
            let work = async {
                if connection.is_none() {
                    *connection = Some(Connection::open(&udid).await?);
                }
                operation(connection.as_mut().expect("just opened")).await
            };
            let result = timeout(OPERATION_TIMEOUT, work).await;
            let result = result.unwrap_or_else(|_| Err(Error::Connection("it took too long".into())));
            if matches!(result, Err(Error::Connection(_))) {
                *connection = None;
            }
            result
        });
        task.await.unwrap_or_else(|error| Err(Error::Connection(error.to_string())))
    }
}

struct Connection {
    adapter: AdapterHandle,
    rsd: RsdHandshake,
    is_wireless: bool,
}

struct DeviceInfo(CoreDeviceServiceClient<Stream>);

impl RsdService for DeviceInfo {
    fn rsd_service_name() -> Cow<'static, str> {
        "com.apple.coredevice.deviceinfo".into()
    }

    async fn from_stream(stream: Stream) -> std::result::Result<Self, IdeviceError> {
        Ok(Self(CoreDeviceServiceClient::new(stream).await?))
    }
}

struct AppControl(CoreDeviceServiceClient<Stream>);

impl RsdService for AppControl {
    fn rsd_service_name() -> Cow<'static, str> {
        "com.apple.coredevice.appservice".into()
    }

    async fn from_stream(stream: Stream) -> std::result::Result<Self, IdeviceError> {
        Ok(Self(CoreDeviceServiceClient::new(stream).await?))
    }
}

impl Connection {
    async fn open(udid: &str) -> Result<Self> {
        let Some(device) = devices_on_usb().await.into_iter().find(|device| device.udid == udid) else {
            let pairing = ios_wifi::pairings().into_iter().find(|pairing| pairing.udid == udid);
            let pairing = pairing.ok_or_else(|| {
                Error::Phone(
                    "The device is no longer connected by USB. To keep using it over Wi-Fi, connect it again and run \
                     phone-control pair."
                        .into(),
                )
            })?;
            let (adapter, rsd) = pairing.connect().await?;
            return Ok(Self { adapter, rsd, is_wireless: true });
        };
        let proxy = CoreDeviceProxy::connect(&provider(&device)).await?;
        let port = proxy.tunnel_info().server_rsd_port;
        let mut adapter = proxy.create_software_tunnel()?.to_async_handle();
        let rsd = RsdHandshake::new(adapter.connect(port).await?).await?;
        Ok(Self { adapter, rsd, is_wireless: false })
    }

    // Boxed, and without the library's own connect call, so the compiler can tell the future is Send.
    fn service<T: RsdService + Send>(&mut self) -> Operation<'_, T> {
        Box::pin(async {
            let name = T::rsd_service_name();
            let port = self.rsd.services.get(name.as_ref()).map(|service| service.port);
            let port = port.ok_or_else(|| {
                Error::Connection(format!(
                    "it does not offer {name}, which needs Developer Mode and the developer disk image that Xcode loads"
                ))
            })?;
            let stream: Stream = Box::new(self.adapter.connect(port).await?);
            Ok(T::from_stream(stream).await?)
        })
    }

    async fn panel(&mut self) -> Result<Panel> {
        let mut info: DeviceInfo = self.service().await?;
        let reply = info.0.invoke_with_plist("com.apple.coredevice.feature.getdisplayinfo", Dictionary::new()).await?;
        let displays = reply.as_dictionary().and_then(|reply| reply.get("displays")?.as_array());
        let built_in: Vec<_> = displays
            .into_iter()
            .flatten()
            .filter_map(Value::as_dictionary)
            .filter(|display| display.get("external").and_then(Value::as_boolean) != Some(true))
            .collect();
        let is_lit = |display: &&&Dictionary| {
            display.get("backlightState").and_then(Value::as_string).is_some_and(|state| state != "off")
        };
        built_in
            .iter()
            .find(is_lit)
            .or(built_in.first())
            .and_then(|display| Panel::from_display(display))
            .ok_or_else(|| Error::Connection("it did not describe its screen".into()))
    }

    async fn settled_screen(&mut self) -> Result<Screen> {
        sleep(SETTLE_AFTER_INPUT).await;
        self.read_screen().await
    }

    async fn read_screen(&mut self) -> Result<Screen> {
        let screen = self.fetch_screen().await?;
        if let Some(pid) = screen.pid {
            let name = if screen.app.is_empty() { "The app" } else { &screen.app };
            self.check_running(pid, name).await?;
        }
        Ok(self.panel().await?.align(screen))
    }

    async fn fetch_screen(&mut self) -> Result<Screen> {
        let screen = self.fetch_screen_within(READ_PATIENCE).await;
        let is_stuck = match &screen {
            Ok(screen) => !screen.complete,
            Err(error) => matches!(error, Error::Phone(_)),
        };
        if !is_stuck || STOPPING.is_cancelled() {
            return screen;
        }
        // After a read is cut off, as when the cable is pulled, later ones can hang while asking again works.
        self.fetch_screen_within(SECOND_READ_PATIENCE).await.or(screen)
    }

    async fn fetch_screen_within(&mut self, patience: Duration) -> Result<Screen> {
        self.service::<Accessibility>().await?.read_screen(patience, &STOPPING).await
    }

    async fn check_running(&mut self, pid: u32, name: &str) -> Result<()> {
        // A failed check must not spoil the read, so it counts as running.
        match timeout(HEALTH_TIMEOUT, self.processes()).await {
            Ok(Ok(running)) if !running.is_empty() && !running.contains(&pid) => {
                let report = timeout(CRASH_REPORT_TIMEOUT, self.crash_report(pid)).await.ok().and_then(Result::ok);
                let report = report.unwrap_or_else(|| "No crash report was found.".into());
                Err(Error::Phone(format!("{name} closed unexpectedly.\n{report}")))
            }
            _ => Ok(()),
        }
    }

    async fn processes(&mut self) -> Result<Vec<u32>> {
        let mut apps: AppServiceClient<Stream> = self.service().await?;
        Ok(apps.list_processes().await?.into_iter().map(|process| process.pid).collect())
    }

    async fn crash_report(&mut self, pid: u32) -> Result<String> {
        let dated = Regex::new(r"-(\d{4}-\d{2}-\d{2}-\d{6})[^/]*\.ips$").expect("valid pattern");
        let mut reports: CrashReportCopyMobileClient = self.service().await?;
        loop {
            let mut files: Vec<_> = reports
                .ls(None)
                .await?
                .into_iter()
                .filter_map(|file| Some((dated.captures(&file)?[1].to_owned(), file)))
                .collect();
            files.sort_unstable_by(|first, second| second.cmp(first));
            for (_, file) in files.into_iter().take(3) {
                if let Some(report) = describe_report(&reports.pull(file).await?, pid) {
                    return Ok(report);
                }
            }
            sleep(CRASH_REPORT_PAUSE).await;
        }
    }

    async fn launch(
        &mut self,
        app: &str,
        restart: bool,
        options: HashMap<String, String>,
        arguments: Vec<String>,
        link: Option<String>,
    ) -> Result<u32> {
        // The library has a call for this, but it cannot pass a link.
        let mut platform_options = Cursor::new(Vec::new());
        Value::Dictionary(Dictionary::new())
            .to_writer_xml(&mut platform_options)
            .map_err(|error| Error::Phone(error.to_string()))?;
        let environment = options.into_iter().map(|(name, value)| (name, Value::String(value))).collect();
        let mut settings = dictionary([
            ("arguments", Value::Array(arguments.into_iter().map(Value::String).collect())),
            ("environmentVariables", Value::Dictionary(environment)),
            ("standardIOUsesPseudoterminals", true.into()),
            ("startStopped", false.into()),
            ("terminateExisting", restart.into()),
            ("user", Value::Dictionary(dictionary([("shortName", "mobile".into())]))),
            ("platformSpecificOptions", Value::Data(platform_options.into_inner())),
        ]);
        if let Some(link) = link {
            settings.insert("payloadURL".into(), Value::Dictionary(dictionary([("relative", link.into())])));
        }
        let identifier = dictionary([("_0", app.into())]);
        let request = dictionary([
            (
                "applicationSpecifier",
                Value::Dictionary(dictionary([("bundleIdentifier", Value::Dictionary(identifier))])),
            ),
            ("options", Value::Dictionary(settings)),
            ("standardIOIdentifiers", Value::Dictionary(Dictionary::new())),
        ]);

        let mut apps: AppControl = self.service().await?;
        let reply = apps.0.invoke_with_plist("com.apple.coredevice.feature.launchapplication", request).await?;
        let pid = reply
            .as_dictionary()
            .and_then(|reply| reply.get("processToken")?.as_dictionary()?.get("processIdentifier"));
        pid.and_then(|pid| pid.as_unsigned_integer().or_else(|| pid.as_signed_integer().map(|pid| pid as u64)))
            .map(|pid| pid as u32)
            .ok_or_else(|| Error::Phone(format!("{app} did not start.")))
    }

    async fn launched_screen(
        &mut self,
        pid: u32,
        app: &str,
        accept: impl Fn(&Screen) -> bool,
    ) -> Result<std::result::Result<Screen, Screen>> {
        let mut screen = Screen::default();
        for _ in 0..LAUNCH_READS {
            screen = self.settled_screen().await?;
            if screen.pid.is_none_or(|shown| shown == pid) || accept(&screen) {
                return Ok(Ok(screen));
            }
        }
        self.check_running(pid, app).await?;
        Ok(Err(screen))
    }

    async fn touchscreen(&mut self) -> Result<IndigoHidClient<Stream>> {
        let hid = self.service().await?;
        // The phone adds a virtual touchscreen for every connection, and silently drops touches until it is ready.
        sleep(TOUCHSCREEN_SETTLE).await;
        Ok(hid)
    }

    async fn tap(&mut self, point: (f64, f64), hold: Duration, times: u32) -> Result<()> {
        let point = self.panel().await?.touch(point)?;
        let mut hid = self.touchscreen().await?;
        for tap in 0..times {
            if tap > 0 {
                sleep(MULTI_TAP_GAP).await;
            }
            touch(&mut hid, point, DigitizerEventType::Start, DigitizerEdge::None).await?;
            sleep(hold).await;
            touch(&mut hid, point, DigitizerEventType::End, DigitizerEdge::None).await?;
        }
        sleep(TOUCH_DELIVERY).await;
        Ok(())
    }

    async fn drag(&mut self, panel: Panel, from: (f64, f64), to: (f64, f64), duration: Duration) -> Result<()> {
        let edge = panel.system_edge(from.1);
        let (from, to) = (panel.touch(from)?, panel.touch(to)?);
        let mut hid = self.touchscreen().await?;
        touch(&mut hid, from, DigitizerEventType::Start, edge).await?;
        for step in 1..=DRAG_STEPS {
            sleep(duration / DRAG_STEPS).await;
            let progress = f64::from(step) / f64::from(DRAG_STEPS);
            let point = (from.0 + (to.0 - from.0) * progress, from.1 + (to.1 - from.1) * progress);
            touch(&mut hid, point, DigitizerEventType::Position, edge).await?;
        }
        touch(&mut hid, to, DigitizerEventType::End, edge).await?;
        sleep(TOUCH_DELIVERY).await;
        Ok(())
    }

    async fn type_text(&mut self, text: &str, replace: bool, submit: bool) -> Result<()> {
        let mut keyboard = Keyboard::attach(self.service().await?).await?;
        let typed = self.type_on(&mut keyboard, text, replace, submit).await;
        keyboard.detach().await;
        typed
    }

    async fn type_on(&mut self, keyboard: &mut Keyboard, text: &str, replace: bool, submit: bool) -> Result<()> {
        if replace {
            keyboard.press(&[KEY_COMMAND, KEY_A]).await?;
            keyboard.press(&[KEY_BACKSPACE]).await?;
        }
        if !text.is_empty() {
            // Pasting keeps accents intact; key codes follow the phone's keyboard layout.
            let mut clipboard: PasteboardServiceClient<Stream> = self.service().await?;
            let previous = clipboard.get(CLIPBOARD).await?.text().unwrap_or_default();
            clipboard.set_text(text, CLIPBOARD).await?;
            let pasted = keyboard.press(&[KEY_COMMAND, KEY_V]).await;
            sleep(PASTE_SETTLE).await;
            clipboard.set_text(&previous, CLIPBOARD).await?;
            pasted?;
        }
        if submit {
            keyboard.press(&[KEY_RETURN]).await?;
        }
        Ok(())
    }
}

async fn touch(
    hid: &mut IndigoHidClient<Stream>,
    point: (f64, f64),
    event: DigitizerEventType,
    edge: DigitizerEdge,
) -> Result<()> {
    Ok(hid.send_digitizer(point, None, event, edge, DigitizerTarget::MainScreen).await?)
}

struct Keyboard {
    hid: UniversalHidServiceClient<Stream>,
    service: MainKeyboardService,
}

impl Keyboard {
    async fn attach(mut hid: UniversalHidServiceClient<Stream>) -> Result<Self> {
        let service = hid.create_main_keyboard().await.map_err(keyboard_failed)?;
        sleep(KEYBOARD_SETTLE).await;
        Ok(Self { hid, service })
    }

    async fn press(&mut self, keys: &[u16]) -> Result<()> {
        let mut held = Vec::new();
        for key in keys {
            held.push(KeyboardUsage::new(*key).map_err(keyboard_failed)?);
            self.hold(&held).await?;
        }
        self.hold(&[]).await?;
        sleep(KEY_PAUSE).await;
        Ok(())
    }

    async fn hold(&mut self, keys: &[KeyboardUsage]) -> Result<()> {
        let held = self.hid.set_main_keyboard_usages(&mut self.service, keys.iter().copied()).await;
        held.map_err(keyboard_failed)?;
        sleep(KEY_PAUSE).await;
        Ok(())
    }

    async fn detach(mut self) {
        let _ = self.hid.remove_main_keyboard(&mut self.service).await;
    }
}

fn keyboard_failed(error: MainKeyboardError) -> Error {
    Error::Connection(error.to_string())
}

fn dictionary<const N: usize>(entries: [(&str, Value); N]) -> Dictionary {
    entries.into_iter().map(|(key, value)| (key.to_owned(), value)).collect()
}
