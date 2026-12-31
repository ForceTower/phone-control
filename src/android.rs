use std::{
    collections::HashMap,
    env,
    path::PathBuf,
    process::Stdio,
    sync::{LazyLock, RwLock},
    time::Duration,
};

use base64::{Engine, prelude::BASE64_STANDARD};
use regex::Regex;
use tokio::{
    io::AsyncWriteExt,
    process::Command,
    sync::{Mutex, MutexGuard, OnceCell},
    time::{sleep, timeout},
};

use crate::{
    android_awake::{self, Display, KeepAwake},
    android_screen::parse_dump,
    android_wifi,
    crash::describe_logcat,
    error::{Error, Result},
    picture::scaled_jpeg,
    screen::{ASLEEP, Direction, Screen},
};

const BUTTONS: [(&str, u32); 5] = [("home", 3), ("back", 4), ("volume_up", 24), ("volume_down", 25), ("lock", 26)];
const SELECT_ALL_AND_DELETE: &str = "input keycombination 113 29; input keyevent 67";
const ENTER: &str = "input keyevent 66";
const PASTE: &str = "input keyevent 279";
const MULTI_TAP_GAP: &str = "; sleep 0.05; ";
const LAUNCHER: &str = "--brief -a android.intent.action.MAIN -c android.intent.category.LAUNCHER";

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const SCROLL_DURATION: Duration = Duration::from_millis(400);
const SETTLE_AFTER_INPUT: Duration = Duration::from_millis(300);
const PASTE_SETTLE: Duration = Duration::from_millis(500);
const PAIR_PATIENCE: Duration = Duration::from_secs(30);
const CONNECT_PATIENCE: Duration = Duration::from_secs(15);

pub const HELPER: &str = "/data/local/tmp/phone-control.jar";
const HELPER_CONTENTS: &[u8] = include_bytes!("../assets/helper.jar");
const PNG_START: &[u8] = b"\x89PNG";
const ALLOW: &str = "Unlock it and accept the USB debugging prompt on its screen. If there is none, plug it in again.";

static NUMBERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+").expect("valid pattern"));

pub struct AndroidPhone {
    serial: String,
    lock: Mutex<()>,
    transport: RwLock<String>,
    helper: OnceCell<()>,
    awake: Mutex<KeepAwake>,
}

#[derive(Debug, PartialEq)]
pub struct Attached {
    pub id: String,
    pub is_ready: bool,
    needs_permission: bool,
    is_usb: bool,
    name: String,
}

pub async fn list() -> Vec<(String, String)> {
    let mut attached = attached().await.unwrap_or_default();
    attached.retain(|phone| phone.is_ready);
    let mut wireless = Vec::new();
    for (serial, name) in android_wifi::paired() {
        let on_usb = attached.iter().any(|phone| phone.id == serial);
        if on_usb && !attached.iter().any(|phone| android_wifi::is_address(&phone.id)) {
            continue;
        }
        let Some(address) = android_wifi::find(&serial).await else { continue };
        attached.retain(|phone| phone.id != address);
        if !on_usb && android_wifi::is_reachable(&address).await {
            wireless.push((serial, format!("{name}, on Wi-Fi")));
        }
    }
    let is_listed_by_serial = |phone: &Attached| {
        android_wifi::serial_of(&phone.id).is_some_and(|serial| {
            attached.iter().any(|other| other.id == serial) || wireless.iter().any(|(other, _)| other == serial)
        })
    };
    let others = attached.iter().filter(|phone| !is_listed_by_serial(phone));
    let mut found: Vec<_> = others.map(|phone| (phone.id.clone(), phone.name.clone())).collect();
    found.append(&mut wireless);
    found
}

// A phone that is new to this computer cannot be used yet, and looks as if it were not connected.
pub async fn missing_permission(id: Option<&str>) -> Option<String> {
    let attached = attached().await.unwrap_or_default();
    let waiting = attached.iter().find(|phone| phone.needs_permission && id.is_none_or(|id| phone.id == id))?;
    Some(format!("The Android phone {} is connected, but does not allow this computer yet. {ALLOW}", waiting.id))
}

pub async fn pair_connected() -> Vec<(String, Result<()>)> {
    let mut results = Vec::new();
    for phone in attached().await.unwrap_or_default() {
        if phone.needs_permission {
            results.push((format!("{} {}", phone.name, phone.id), Err(Error::Phone(ALLOW.into()))));
        } else if phone.is_ready && phone.is_usb {
            let result = pair(&phone).await;
            results.push((phone.name, result));
        }
    }
    results
}

async fn pair(phone: &Attached) -> Result<()> {
    let shell = async |command| -> Result<String> {
        let output = adb(&["-s", &phone.id, "shell", command], &[]).await?;
        Ok(String::from_utf8_lossy(&output).trim().to_owned())
    };
    if shell("cmd adb is-wifi-supported").await? != "true" {
        return Err(Error::Phone("It does not support wireless debugging.".into()));
    }
    let was_on = shell("settings get global adb_wifi_enabled").await? == "1";
    if !was_on {
        println!("{}: turning on wireless debugging. If the phone asks, allow it on this network.", phone.name);
        shell("settings put global adb_wifi_enabled 1").await?;
    }
    if android_wifi::connect(&phone.id, PAIR_PATIENCE).await.is_none() {
        if !was_on {
            shell("settings put global adb_wifi_enabled 0").await?;
        }
        return Err(Error::Phone(
            "It was not found on Wi-Fi. Check that it is on the same network, and that you chose to always allow USB \
             debugging from this computer."
                .into(),
        ));
    }
    keep_only_usb(&phone.id).await?;
    // Turning on wireless debugging can make adb connect to a phone it already knew.
    for other in attached().await? {
        if android_wifi::serial_of(&other.id) == Some(&phone.id) {
            android_wifi::disconnect(&other.id).await;
        }
    }
    android_wifi::remember(&phone.id, &phone.name)
}

// The user's own adb commands fail when a phone is connected twice.
async fn keep_only_usb(serial: &str) -> Result<()> {
    if attached().await?.iter().any(|phone| android_wifi::is_address(&phone.id))
        && let Some(address) = android_wifi::find(serial).await
    {
        android_wifi::disconnect(&address).await;
    }
    Ok(())
}

pub async fn attached() -> Result<Vec<Attached>> {
    let output = adb(&["devices", "-l"], &[]).await?;
    Ok(parse_devices(&String::from_utf8_lossy(&output)))
}

fn parse_devices(output: &str) -> Vec<Attached> {
    let phone = |line: &str| {
        let mut words = line.split_whitespace();
        let (id, state) = (words.next()?, words.next()?);
        let name = words.clone().find_map(|word| word.strip_prefix("model:")).unwrap_or("Android phone");
        Some(Attached {
            id: id.into(),
            is_ready: state == "device",
            needs_permission: state == "unauthorized",
            is_usb: words.any(|word| word.starts_with("usb:")),
            name: name.replace('_', " "),
        })
    };
    output.lines().filter(|line| !line.starts_with("List of") && !line.starts_with('*')).filter_map(phone).collect()
}

fn find_adb() -> Option<PathBuf> {
    let on_path = env::var_os("PATH").into_iter().flat_map(|path| env::split_paths(&path).collect::<Vec<_>>());
    let home = env::home_dir().unwrap_or_default();
    let sdks = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .into_iter()
        .filter_map(env::var_os)
        .map(PathBuf::from)
        .chain([home.join("Library/Android/sdk"), home.join("Android/Sdk")])
        .map(|sdk| sdk.join("platform-tools"));
    on_path.chain(sdks).map(|folder| folder.join("adb")).find(|adb| adb.is_file())
}

pub fn adb_command(arguments: &[&str]) -> Result<Command> {
    let adb = find_adb()
        .ok_or_else(|| Error::Phone("adb was not found. Install Android platform-tools or set ANDROID_HOME.".into()))?;
    let mut command = Command::new(adb);
    command.args(arguments);
    Ok(command)
}

pub async fn adb(arguments: &[&str], input: &[u8]) -> Result<Vec<u8>> {
    let failed = |detail: String| Error::Phone(format!("The Android phone did not complete that: {detail}"));
    let mut process = adb_command(arguments)?
        .stdin(if input.is_empty() { Stdio::null() } else { Stdio::piped() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| failed(error.to_string()))?;
    if let Some(mut stdin) = process.stdin.take() {
        stdin.write_all(input).await.map_err(|error| failed(error.to_string()))?;
    }
    let output = timeout(COMMAND_TIMEOUT, process.wait_with_output())
        .await
        .map_err(|_| failed(format!("it did not answer within {} seconds", COMMAND_TIMEOUT.as_secs())))?
        .map_err(|error| failed(error.to_string()))?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let message = if output.stderr.is_empty() { &output.stdout } else { &output.stderr };
    Err(failed(String::from_utf8_lossy(message).trim().chars().take(500).collect()))
}

impl AndroidPhone {
    pub fn new(serial: String) -> Self {
        let transport = RwLock::new(serial.clone());
        Self { serial, lock: Mutex::default(), transport, helper: OnceCell::new(), awake: Mutex::default() }
    }

    pub async fn set_display(&self, display: Display) -> Result<()> {
        let _busy = self.reserve().await?;
        // The latest request wins over phone-control screen-off.
        self.shell(&android_awake::stop_keeping_dark()).await?;
        self.awake.lock().await.set_display(display).await
    }

    pub async fn keep_dark(&self, dark: bool) -> Result<()> {
        let _busy = self.connect().await?;
        self.install_helper().await?;
        let command = if dark { android_awake::keep_dark() } else { android_awake::light() };
        android_awake::check_answer(self.shell(&command).await?.trim())
    }

    pub async fn read_screen(&self) -> Result<Screen> {
        let action = self.begin().await?;
        let screen = self.read().await?;
        self.check_crash(action, screen).await
    }

    pub async fn screenshot(&self) -> Result<Vec<u8>> {
        let _busy = self.reserve().await?;
        let output = self.adb(&["exec-out", "screencap -p"], &[]).await?;
        // Phones with several displays print a warning before the picture.
        let start = output.windows(PNG_START.len()).position(|bytes| bytes == PNG_START).unwrap_or(0);
        scaled_jpeg(&output[start..], self.scale().await?)
    }

    pub async fn tap(&self, target: &str, hold: Duration, times: usize) -> Result<Screen> {
        let action = self.begin().await?;
        let point = self.read().await.map_err(Error::before_action)?.pick(target)?.point;
        self.swipe(point, point, hold, times).await?;
        self.finish(action).await
    }

    pub async fn tap_point(&self, point: (f64, f64), hold: Duration, times: usize) -> Result<Screen> {
        let action = self.begin().await?;
        self.swipe(point, point, hold, times).await?;
        self.finish(action).await
    }

    pub async fn drag(&self, from: (f64, f64), to: (f64, f64), duration: Duration) -> Result<Screen> {
        let action = self.begin().await?;
        self.swipe(from, to, duration, 1).await?;
        self.finish(action).await
    }

    pub async fn scroll(&self, direction: Direction) -> Result<Screen> {
        let action = self.begin().await?;
        let (width, height) = self.size().await?;
        let on_screen = |(x, y): (f64, f64)| (x * width, y * height);
        let (from, to) = direction.stroke_fractions();
        self.swipe(on_screen(from), on_screen(to), SCROLL_DURATION, 1).await?;
        self.finish(action).await
    }

    pub async fn type_text(&self, text: &str, replace: bool, submit: bool) -> Result<Screen> {
        let action = self.begin().await?;
        if replace {
            self.shell(SELECT_ALL_AND_DELETE).await?;
        }
        if is_plain(text) {
            self.shell(&format!("input text {}", quote(text)?)).await?;
        } else if !text.is_empty() {
            let previous = self.swap_clipboard(&BASE64_STANDARD.encode(text)).await?;
            let pasted = self.shell(PASTE).await;
            sleep(PASTE_SETTLE).await;
            self.swap_clipboard(&previous).await?;
            pasted?;
        }
        if submit {
            self.shell(ENTER).await?;
        }
        self.finish(action).await
    }

    pub async fn press_button(&self, name: &str) -> Result<()> {
        let button = BUTTONS.iter().find(|(button, _)| *button == name);
        let (_, code) = button.ok_or_else(|| Error::Phone(format!("There is no {name} button.")))?;
        let _busy = self.reserve().await?;
        self.shell(&format!("input keyevent {code}")).await.map(drop)
    }

    pub async fn launch_app(
        &self,
        app: &str,
        restart: bool,
        options: &HashMap<String, String>,
        arguments: &[String],
    ) -> Result<Screen> {
        if !arguments.is_empty() {
            return Err(Error::Phone("Android apps take no launch arguments. Use options instead.".into()));
        }
        let action = self.begin().await?;
        let answer = self.shell(&format!("cmd package resolve-activity {LAUNCHER} {}", quote(app)?)).await?;
        let activity = answer.trim().lines().last().filter(|line| line.contains('/')).ok_or_else(|| {
            Error::Phone(format!("\"{app}\" is not installed or cannot be opened. Use list_apps to find its id."))
        })?;
        let mut intent = String::new();
        // A running app may ignore new options, so they need a fresh start.
        if restart || !options.is_empty() {
            // Another app's screen can sit on top of this one's task and survive a force stop.
            intent += "-S --activity-clear-task ";
        }
        intent += &format!("-n {}", quote(activity)?);
        for (name, value) in options {
            intent += &format!(" --es {} {}", quote(name)?, quote(value)?);
        }
        self.shell(&format!("am start -W {intent}")).await?;
        self.opened(action, Some(app)).await
    }

    pub async fn open_link(&self, link: &str, app: Option<&str>) -> Result<Screen> {
        let action = self.begin().await?;
        let mut intent = format!("-a android.intent.action.VIEW -d {}", quote(link)?);
        if let Some(app) = app {
            intent += &format!(" -p {}", quote(app)?);
        }
        self.shell(&format!("am start -W {intent}")).await?;
        self.opened(action, app).await
    }

    pub async fn list_apps(&self) -> Result<Vec<(String, String)>> {
        let activity = Regex::new(r"(?m)^\s*([\w.]+)/").expect("valid pattern");
        let _busy = self.reserve().await?;
        let output = self.shell(&format!("cmd package query-activities {LAUNCHER}")).await?;
        let mut apps: Vec<_> = activity.captures_iter(&output).map(|app| (app[1].to_owned(), String::new())).collect();
        apps.sort_unstable();
        apps.dedup();
        Ok(apps)
    }

    async fn begin(&self) -> Result<Action<'_>> {
        let busy = self.reserve().await?;
        let now = self.shell("date +%s.%N").await?;
        Ok(Action { started: now.trim().chars().take(14).collect(), _busy: busy })
    }

    async fn reserve(&self) -> Result<MutexGuard<'_, ()>> {
        let busy = self.connect().await?;
        // The phone still works without this, so a failure must not spoil the action.
        if self.install_helper().await.is_ok() {
            let transport = self.transport.read().expect("not poisoned").clone();
            let _ = self.awake.lock().await.renew(&transport).await;
        }
        Ok(busy)
    }

    async fn connect(&self) -> Result<MutexGuard<'_, ()>> {
        let busy = self.lock.lock().await;
        let attached = attached().await?;
        let is_paired = android_wifi::paired().contains_key(&self.serial);
        let mut transport = self.serial.clone();
        if attached.iter().any(|phone| phone.id == self.serial && phone.is_ready) {
            if is_paired && attached.iter().any(|phone| android_wifi::is_address(&phone.id)) {
                keep_only_usb(&self.serial).await?;
            }
        } else if is_paired {
            transport = android_wifi::connect(&self.serial, CONNECT_PATIENCE).await.ok_or_else(|| {
                Error::Phone(
                    "The phone is not connected by USB and was not found on Wi-Fi. Check that it is awake and on the \
                     same network. If wireless debugging was turned off, connect it by USB and run phone-control pair."
                        .into(),
                )
            })?;
        } else if attached.iter().all(|phone| phone.id != self.serial) {
            return Err(Error::Phone(
                "The phone is no longer connected. To keep using it over Wi-Fi, connect it by USB and run \
                 phone-control pair."
                    .into(),
            ));
        }
        *self.transport.write().expect("not poisoned") = transport;
        Ok(busy)
    }

    async fn install_helper(&self) -> Result<()> {
        // Another server may be running the current file, so replace it instead of writing into it.
        let install = format!("cat > {HELPER}.$$ && mv {HELPER}.$$ {HELPER}");
        // Not exec-in, which ends before the file is moved into place.
        let installed =
            self.helper.get_or_try_init(async || self.adb(&["shell", "-T", &install], HELPER_CONTENTS).await.map(drop));
        installed.await.copied()
    }

    async fn finish(&self, action: Action<'_>) -> Result<Screen> {
        sleep(SETTLE_AFTER_INPUT).await;
        let screen = match self.read().await {
            // Input does nothing on a sleeping phone, so this one is a failure.
            Err(Error::Phone(message)) if message == ASLEEP => return Err(Error::Phone(message)),
            Err(error) => Screen::unread(&error),
            Ok(screen) => screen,
        };
        self.check_crash(action, screen).await
    }

    async fn check_crash(&self, action: Action<'_>, screen: Screen) -> Result<Screen> {
        // A failed check must not hide that the action worked.
        let log = self.shell(&format!("logcat -b crash -d -v raw -T {}", action.started)).await.unwrap_or_default();
        match describe_logcat(&log) {
            Some(crash) => Err(Error::Phone(format!("{crash}\n\nThe screen now:\n{screen}"))),
            None => Ok(screen),
        }
    }

    async fn opened(&self, action: Action<'_>, app: Option<&str>) -> Result<Screen> {
        let screen = self.finish(action).await?;
        // An app may open another app's screen, so a different package alone is not a failure.
        if app != Some(&screen.app) && screen.is_locked {
            return Err(Error::Phone(format!(
                "{} was opened but is not in front, because the phone is locked.",
                app.unwrap_or("It")
            )));
        }
        Ok(screen)
    }

    async fn read(&self) -> Result<Screen> {
        // A sleeping phone still describes the screen it last showed.
        let (state, screen) = tokio::join!(self.state(), self.dump());
        match state? {
            State::Asleep => Err(Error::Phone(ASLEEP.into())),
            state => Ok(Screen { is_locked: state == State::Locked, ..screen? }),
        }
    }

    async fn dump(&self) -> Result<Screen> {
        let scale = self.scale().await?;
        let read = format!("CLASSPATH={HELPER}:/system/framework/uiautomator.jar app_process /system/bin ReadScreen");
        if self.install_helper().await.is_ok()
            && let Ok(output) = self.shell(&read).await
            && let Some(screen) = parse_dump(&output, scale)
        {
            return Ok(Screen { complete: output.trim_end().ends_with("screen:still"), ..screen });
        }
        // Slower, and it gives up on a screen that never stops changing.
        let output = self.adb(&["exec-out", "uiautomator dump /dev/tty"], &[]).await?;
        let output = String::from_utf8_lossy(&output);
        parse_dump(&output, scale).ok_or_else(|| {
            let detail: String = output.trim().chars().take(300).collect();
            Error::Unreadable(format!("Android said: {detail}"))
        })
    }

    async fn state(&self) -> Result<State> {
        Ok(parse_state(&self.shell("dumpsys power | grep mWakefulness=; dumpsys window policy").await?))
    }

    async fn swipe(&self, from: (f64, f64), to: (f64, f64), duration: Duration, times: usize) -> Result<()> {
        let (width, height) = self.size().await?;
        for (x, y) in [from, to] {
            if !(0.0..=width).contains(&x) || !(0.0..=height).contains(&y) {
                return Err(Error::Phone(format!("({x:.0}, {y:.0}) is outside the {width:.0}x{height:.0} screen.")));
            }
        }
        let scale = self.scale().await?;
        let [x1, y1, x2, y2] = [from.0, from.1, to.0, to.1].map(|side| (side * scale).round());
        let swipe = format!("input swipe {x1} {y1} {x2} {y2} {}", duration.as_millis());
        self.shell(&vec![swipe; times].join(MULTI_TAP_GAP)).await.map(drop)
    }

    async fn scale(&self) -> Result<f64> {
        let output = self.shell("wm density").await?;
        // The last number is the one in use, when the density was overridden.
        let density: Option<f64> = NUMBERS.find_iter(&output).last().and_then(|number| number.as_str().parse().ok());
        density
            .map(|density| density / 160.0)
            .ok_or_else(|| Error::Phone("The phone did not report its density.".into()))
    }

    async fn size(&self) -> Result<(f64, f64)> {
        let output = self.shell("dumpsys window displays | grep -m1 -oE 'cur=[0-9]+x[0-9]+'").await?;
        let sides: Vec<f64> = NUMBERS.find_iter(&output).filter_map(|number| number.as_str().parse().ok()).collect();
        let [width, height] = sides[..] else {
            return Err(Error::Phone("The phone did not report its screen size.".into()));
        };
        let scale = self.scale().await?;
        Ok((width / scale, height / scale))
    }

    async fn swap_clipboard(&self, encoded: &str) -> Result<String> {
        self.install_helper().await?;
        let output = self.shell(&format!("CLASSPATH={HELPER} app_process / Clipboard {encoded}")).await?;
        output.lines().find_map(|line| line.strip_prefix("previous:")).map(|text| text.trim().to_owned()).ok_or_else(
            || {
                let detail: String = output.trim().chars().take(300).collect();
                Error::Phone(format!("The phone's clipboard could not be used: {detail}"))
            },
        )
    }

    async fn shell(&self, command: &str) -> Result<String> {
        let output = self.adb(&["shell", command], &[]).await?;
        Ok(String::from_utf8_lossy(&output).into_owned())
    }

    async fn adb(&self, arguments: &[&str], input: &[u8]) -> Result<Vec<u8>> {
        let transport = self.transport.read().expect("not poisoned").clone();
        adb(&[&["-s", &transport], arguments].concat(), input).await
    }
}

struct Action<'a> {
    started: String,
    _busy: MutexGuard<'a, ()>,
}

#[derive(Debug, PartialEq)]
enum State {
    Unlocked,
    Locked,
    Asleep,
}

fn parse_state(output: &str) -> State {
    let has = |start: &str| output.lines().any(|line| line.trim_start().starts_with(start));
    if !has("mWakefulness=Awake") {
        State::Asleep
    // An app such as the camera can be used in front of the lock screen.
    } else if has("showing=true") && !has("occluded=true") {
        State::Locked
    } else {
        State::Unlocked
    }
}

fn is_plain(text: &str) -> bool {
    // Android's input command only knows ASCII, and turns "%s" into a space.
    !text.is_empty() && text.bytes().all(|byte| (b' '..=b'~').contains(&byte)) && !text.contains("%s")
}

fn quote(text: &str) -> Result<String> {
    let quoted = shlex::try_quote(text).map_err(|_| Error::Phone("Text cannot contain a null character.".into()))?;
    Ok(quoted.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_asleep_locked_and_unlocked_apart() {
        let state = |awake, showing, occluded| {
            parse_state(&format!("  mWakefulness={awake}\n      showing={showing}\n      occluded={occluded}\n"))
        };
        assert_eq!(state("Dozing", true, false), State::Asleep);
        assert_eq!(state("Asleep", false, false), State::Asleep);
        assert_eq!(state("Awake", true, false), State::Locked);
        assert_eq!(state("Awake", true, true), State::Unlocked);
        assert_eq!(state("Awake", false, false), State::Unlocked);
    }

    #[test]
    fn reads_how_each_phone_is_connected() {
        let output = "* daemon started successfully\n\
            List of devices attached\n\
            SERIAL                 device usb:1X product:p model:Test_Phone device:d transport_id:1\n\
            OTHER                  unauthorized usb:2X transport_id:2\n\
            adb-SERIAL-aaaaaa._adb-tls-connect._tcp device product:p model:Test_Phone device:d transport_id:3\n\n";
        let phone = |id: &str, is_ready, is_usb, name: &str| Attached {
            id: id.into(),
            is_ready,
            needs_permission: !is_ready,
            is_usb,
            name: name.into(),
        };
        let expected = [
            phone("SERIAL", true, true, "Test Phone"),
            phone("OTHER", false, true, "Android phone"),
            phone("adb-SERIAL-aaaaaa._adb-tls-connect._tcp", true, false, "Test Phone"),
        ];
        assert_eq!(parse_devices(output), expected);
    }
}
