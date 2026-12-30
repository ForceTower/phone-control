use std::{collections::HashMap, ops::RangeInclusive, sync::LazyLock, time::Duration};

use base64::{Engine, prelude::BASE64_STANDARD};
use regex::Regex;
use rmcp::{
    ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::Deserialize;
use tokio::time::{Instant, sleep};

use crate::{
    android,
    android_awake::Display,
    devices::{self, Phones},
    error::Error,
    screen::{Direction, Screen},
};

const INSTRUCTIONS: &str = "\
Drives real iPhones, iPads and Android phones connected to this computer.
Start with read_screen: it is text, and gives each element's label, id and position.
Prefer tap with an id or label. Use screenshot and tap_point only for things read_screen does not list.
Positions are in points from the top left, and match pixels in the screenshot.
Actions return the screen as it looks afterwards, so there is no need to read it again.
If something is still loading, use wait_for rather than reading again and again.
Only visible elements are listed; scroll to reach more.
With several phones connected, pass device on every call; list_devices gives the ids.
This is someone's real phone: ask before sending, buying, deleting or changing settings they did not mention.";

const WAIT_PAUSE: Duration = Duration::from_millis(300);

static FULL_LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-zA-Z][a-zA-Z0-9+.-]*:").expect("valid pattern"));

type Answer = Result<String, String>;

#[derive(Deserialize, JsonSchema)]
struct OnDevice {
    /// Id from list_devices; only needed with several phones
    device: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct WaitFor {
    target: String,
    /// Seconds to wait before giving up
    #[schemars(range(min = 1, max = 50))]
    #[serde(default = "default_timeout")]
    timeout: f64,
    #[serde(default)]
    gone: bool,
    /// Id from list_devices; only needed with several phones
    device: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct Tap {
    target: String,
    /// Seconds to hold; about 1 is a long press
    #[schemars(range(min = 0.05, max = 5))]
    #[serde(default = "default_hold")]
    hold: f64,
    /// How many quick taps; 2 is a double tap
    #[schemars(range(min = 1, max = 3))]
    #[serde(default = "default_times")]
    times: u32,
    /// Id from list_devices; only needed with several phones
    device: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct TapPoint {
    x: f64,
    y: f64,
    /// Seconds to hold; about 1 is a long press
    #[schemars(range(min = 0.05, max = 5))]
    #[serde(default = "default_hold")]
    hold: f64,
    /// How many quick taps; 2 is a double tap
    #[schemars(range(min = 1, max = 3))]
    #[serde(default = "default_times")]
    times: u32,
    /// Id from list_devices; only needed with several phones
    device: Option<String>,
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Deserialize, JsonSchema)]
struct Scroll {
    direction: ScrollDirection,
    /// Id from list_devices; only needed with several phones
    device: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct Drag {
    from_x: f64,
    from_y: f64,
    to_x: f64,
    to_y: f64,
    /// Seconds the drag takes
    #[schemars(range(min = 0.1, max = 5))]
    #[serde(default = "default_drag")]
    duration: f64,
    /// Id from list_devices; only needed with several phones
    device: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct TypeText {
    text: String,
    #[serde(default)]
    replace: bool,
    #[serde(default)]
    submit: bool,
    /// Id from list_devices; only needed with several phones
    device: Option<String>,
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Button {
    Home,
    Back,
    Lock,
    VolumeUp,
    VolumeDown,
}

#[derive(Deserialize, JsonSchema)]
struct PressButton {
    name: Button,
    /// Id from list_devices; only needed with several phones
    device: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct SetDisplay {
    on: bool,
    /// Android only, with on=false: keep it off, and the phone awake and unlocked, for as long as this session lasts.
    /// Pressing the power button ends it. Only when the user asks for it
    #[serde(default)]
    indefinitely: bool,
    /// Id from list_devices; only needed with several phones
    device: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct LaunchApp {
    app: String,
    #[serde(default)]
    restart: bool,
    /// Settings a debug build reads at launch: iOS environment variables, or Android string extras
    options: Option<HashMap<String, String>>,
    /// iOS only: launch arguments, such as ["-AppleLanguages", "(en)"]
    arguments: Option<Vec<String>>,
    /// Id from list_devices; only needed with several phones
    device: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct OpenLink {
    link: String,
    app: Option<String>,
    /// Id from list_devices; only needed with several phones
    device: Option<String>,
}

fn default_timeout() -> f64 {
    15.0
}

fn default_hold() -> f64 {
    0.05
}

fn default_times() -> u32 {
    1
}

fn default_drag() -> f64 {
    0.4
}

pub struct PhoneControl {
    phones: Phones,
    tool_router: ToolRouter<Self>,
}

impl PhoneControl {
    pub fn new() -> Self {
        Self { phones: Phones::default(), tool_router: Self::tool_router() }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for PhoneControl {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

#[tool_router]
impl PhoneControl {
    #[tool(description = "List the connected phones and their ids.", annotations(read_only_hint = true))]
    async fn list_devices(&self) -> String {
        let mut devices: Vec<_> = devices::list().await.iter().map(ToString::to_string).collect();
        devices.extend(android::missing_permission(None).await);
        if devices.is_empty() { "No phones are connected.".into() } else { devices.join("\n") }
    }

    #[tool(
        description = "List the visible elements with their labels, ids, values and positions.",
        annotations(read_only_hint = true)
    )]
    async fn read_screen(&self, Parameters(OnDevice { device }): Parameters<OnDevice>) -> Answer {
        answer(async { self.phones.get(device.as_deref()).await?.read_screen().await }).await
    }

    #[tool(description = "Take a picture of the screen.", annotations(read_only_hint = true))]
    async fn screenshot(&self, Parameters(OnDevice { device }): Parameters<OnDevice>) -> Result<ContentBlock, String> {
        let picture = async { self.phones.get(device.as_deref()).await?.screenshot().await };
        let picture = picture.await.map_err(|error: Error| error.to_string())?;
        Ok(ContentBlock::image(BASE64_STANDARD.encode(picture), "image/jpeg"))
    }

    #[tool(
        description = "Wait until the element with this id or label appears, or with gone, until it disappears.",
        annotations(read_only_hint = true)
    )]
    async fn wait_for(&self, Parameters(request): Parameters<WaitFor>) -> Answer {
        let WaitFor { target, timeout, gone, device } = request;
        answer(async {
            let limit = seconds("timeout", timeout, 1.0..=50.0)?;
            let phone = self.phones.get(device.as_deref()).await?;
            let deadline = Instant::now() + limit;
            loop {
                let screen = phone.read_screen().await?;
                if screen.find(&target).is_empty() == gone {
                    return Ok(screen);
                }
                if Instant::now() >= deadline {
                    let problem = if gone { "was still there" } else { "did not appear" };
                    return Err(Error::Phone(format!(
                        "\"{target}\" {problem} after {timeout} seconds. The screen now:\n{screen}"
                    )));
                }
                sleep(WAIT_PAUSE).await;
            }
        })
        .await
    }

    #[tool(description = "Tap the element with this id or label.")]
    async fn tap(&self, Parameters(request): Parameters<Tap>) -> Answer {
        let Tap { target, hold, times, device } = request;
        answer(async {
            let (hold, times) = (seconds("hold", hold, 0.05..=5.0)?, taps(times)?);
            self.phones.get(device.as_deref()).await?.tap(target, hold, times).await
        })
        .await
    }

    #[tool(description = "Tap a position on the screen.")]
    async fn tap_point(&self, Parameters(request): Parameters<TapPoint>) -> Answer {
        let TapPoint { x, y, hold, times, device } = request;
        answer(async {
            let (hold, times) = (seconds("hold", hold, 0.05..=5.0)?, taps(times)?);
            self.phones.get(device.as_deref()).await?.tap_point((x, y), hold, times).await
        })
        .await
    }

    #[tool(description = "Scroll to reveal content in this direction.")]
    async fn scroll(&self, Parameters(Scroll { direction, device }): Parameters<Scroll>) -> Answer {
        let direction = match direction {
            ScrollDirection::Up => Direction::Up,
            ScrollDirection::Down => Direction::Down,
            ScrollDirection::Left => Direction::Left,
            ScrollDirection::Right => Direction::Right,
        };
        answer(async { self.phones.get(device.as_deref()).await?.scroll(direction).await }).await
    }

    #[tool(description = "Drag from one position to another, for sliders, sheets and custom gestures.\n\n\
                          Start at the very top or bottom of the screen for system swipes, such as going Home or \
                          opening notifications.")]
    async fn drag(&self, Parameters(request): Parameters<Drag>) -> Answer {
        let Drag { from_x, from_y, to_x, to_y, duration, device } = request;
        answer(async {
            let duration = seconds("duration", duration, 0.1..=5.0)?;
            self.phones.get(device.as_deref()).await?.drag((from_x, from_y), (to_x, to_y), duration).await
        })
        .await
    }

    #[tool(description = "Type into the focused field; tap the field first. replace clears it before, submit \
                          presses Return after.")]
    async fn type_text(&self, Parameters(request): Parameters<TypeText>) -> Answer {
        let TypeText { text, replace, submit, device } = request;
        answer(async { self.phones.get(device.as_deref()).await?.type_text(text, replace, submit).await }).await
    }

    #[tool(description = "Press a hardware or system button. back is Android only.")]
    async fn press_button(&self, Parameters(PressButton { name, device }): Parameters<PressButton>) -> Answer {
        let name = match name {
            Button::Home => "home",
            Button::Back => "back",
            Button::Lock => "lock",
            Button::VolumeUp => "volume_up",
            Button::VolumeDown => "volume_down",
        };
        let pressed = async { self.phones.get(device.as_deref()).await?.press_button(name).await };
        pressed.await.map_err(|error: Error| error.to_string())?;
        Ok(format!("Pressed {name}."))
    }

    #[tool(
        description = "Turn the display off while the phone stays unlocked and keeps working, or back on. iPhones and \
                          iPads cannot turn it off, so they go to their lowest brightness. Every other tool still \
                          works. It comes back by itself 5 minutes after the last action, unless indefinitely is \
                          set. Use it when the user asks for it."
    )]
    async fn set_display(&self, Parameters(request): Parameters<SetDisplay>) -> Answer {
        let SetDisplay { on, indefinitely, device } = request;
        let display = match (on, indefinitely) {
            (true, _) => Display::On,
            (false, false) => Display::Off,
            (false, true) => Display::KeptOff,
        };
        let changed = async { self.phones.get(device.as_deref()).await?.set_display(display).await };
        changed.await.map(Into::into).map_err(|error: Error| error.to_string())
    }

    #[tool(description = "Open an app by its iOS bundle id or Android package name. restart closes it first, as \
                          options and arguments do.")]
    async fn launch_app(&self, Parameters(request): Parameters<LaunchApp>) -> Answer {
        let LaunchApp { app, restart, options, arguments, device } = request;
        let (options, arguments) = (options.unwrap_or_default(), arguments.unwrap_or_default());
        answer(async { self.phones.get(device.as_deref()).await?.launch_app(app, restart, options, arguments).await })
            .await
    }

    #[tool(description = "Open a web page or deep link. app picks what opens it; on iOS, a deep link needs its \
                          app's bundle id.")]
    async fn open_link(&self, Parameters(OpenLink { link, app, device }): Parameters<OpenLink>) -> Answer {
        answer(async {
            if !FULL_LINK.is_match(&link) {
                return Err(Error::Phone(format!(
                    "\"{link}\" is not a full link. Start it with https:// or an app's own scheme."
                )));
            }
            self.phones.get(device.as_deref()).await?.open_link(link, app).await
        })
        .await
    }

    #[tool(description = "List installed apps with the ids launch_app expects.", annotations(read_only_hint = true))]
    async fn list_apps(&self, Parameters(OnDevice { device }): Parameters<OnDevice>) -> Answer {
        let apps = async { self.phones.get(device.as_deref()).await?.list_apps().await };
        let apps = apps.await.map_err(|error: Error| error.to_string())?;
        let mut lines: Vec<_> =
            apps.into_iter().map(|(app, name)| if name.is_empty() { app } else { format!("{name}: {app}") }).collect();
        lines.sort_unstable();
        Ok(lines.join("\n"))
    }
}

async fn answer(screen: impl Future<Output = Result<Screen, Error>>) -> Answer {
    screen.await.map(|screen| screen.to_string()).map_err(|error| error.to_string())
}

fn seconds(name: &str, value: f64, allowed: RangeInclusive<f64>) -> Result<Duration, Error> {
    if allowed.contains(&value) {
        return Ok(Duration::from_secs_f64(value));
    }
    Err(Error::Phone(format!("{name} must be between {} and {} seconds.", allowed.start(), allowed.end())))
}

fn taps(times: u32) -> Result<u32, Error> {
    if (1..=3).contains(&times) { Ok(times) } else { Err(Error::Phone("times must be between 1 and 3.".into())) }
}
