use std::{collections::HashMap, fmt, sync::Arc, time::Duration};

use tokio::sync::Mutex;

use crate::{
    android::{self, AndroidPhone},
    android_awake::Display,
    error::{Error, Result},
    ios::{self, IPhone},
    screen::{Direction, Screen},
};

pub struct Device {
    id: String,
    name: String,
    is_ios: bool,
}

impl fmt::Display for Device {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {} ({})", self.id, self.name, if self.is_ios { "iOS" } else { "Android" })
    }
}

pub async fn list() -> Vec<Device> {
    let (iphones, androids) = tokio::join!(ios::list(), android::list());
    let device = |is_ios| move |(id, name)| Device { id, name, is_ios };
    iphones.into_iter().map(device(true)).chain(androids.into_iter().map(device(false))).collect()
}

#[derive(Default)]
pub struct Phones(Mutex<HashMap<String, Arc<Phone>>>);

impl Phones {
    pub async fn get(&self, id: Option<&str>) -> Result<Arc<Phone>> {
        if let Some(phone) = id.and_then(|id| self.0.try_lock().ok()?.get(id).cloned()) {
            return Ok(phone);
        }
        let mut devices = list().await;
        devices.retain(|device| id.is_none_or(|id| device.id == id));
        let device = match (devices.len(), id) {
            (1, _) => devices.remove(0),
            (0, id) => {
                if let Some(problem) = android::missing_permission(id).await {
                    return Err(Error::Phone(problem));
                }
                let wanted = id.map_or("No phone is".into(), |id| format!("The phone {id} is"));
                return Err(Error::Phone(format!(
                    "{wanted} not connected. Check the cable, and that the phone trusts this computer. If it is paired for \
                     Wi-Fi, check that it is awake and on the same network."
                )));
            }
            _ => {
                let options: Vec<_> = devices.iter().map(ToString::to_string).collect();
                return Err(Error::Phone(format!(
                    "Several phones are connected. Pass one of these ids as device:\n{}",
                    options.join("\n")
                )));
            }
        };
        let mut open = self.0.lock().await;
        let phone = open.entry(device.id.clone()).or_insert_with(|| {
            Arc::new(if device.is_ios {
                Phone::Apple(IPhone::new(device.id))
            } else {
                Phone::Android(Box::new(AndroidPhone::new(device.id)))
            })
        });
        Ok(phone.clone())
    }
}

pub enum Phone {
    Apple(IPhone),
    Android(Box<AndroidPhone>),
}

impl Phone {
    pub async fn read_screen(&self) -> Result<Screen> {
        match self {
            Self::Apple(phone) => phone.read_screen().await,
            Self::Android(phone) => phone.read_screen().await,
        }
    }

    pub async fn screenshot(&self) -> Result<Vec<u8>> {
        match self {
            Self::Apple(phone) => phone.screenshot().await,
            Self::Android(phone) => phone.screenshot().await,
        }
    }

    pub async fn tap(&self, target: String, hold: Duration, times: u32) -> Result<Screen> {
        match self {
            Self::Apple(phone) => phone.tap(target, hold, times).await,
            Self::Android(phone) => phone.tap(&target, hold, times as usize).await,
        }
    }

    pub async fn tap_point(&self, point: (f64, f64), hold: Duration, times: u32) -> Result<Screen> {
        match self {
            Self::Apple(phone) => phone.tap_point(point, hold, times).await,
            Self::Android(phone) => phone.tap_point(point, hold, times as usize).await,
        }
    }

    pub async fn drag(&self, from: (f64, f64), to: (f64, f64), duration: Duration) -> Result<Screen> {
        match self {
            Self::Apple(phone) => phone.drag(from, to, duration).await,
            Self::Android(phone) => phone.drag(from, to, duration).await,
        }
    }

    pub async fn scroll(&self, direction: Direction) -> Result<Screen> {
        match self {
            Self::Apple(phone) => phone.scroll(direction).await,
            Self::Android(phone) => phone.scroll(direction).await,
        }
    }

    pub async fn type_text(&self, text: String, replace: bool, submit: bool) -> Result<Screen> {
        match self {
            Self::Apple(phone) => phone.type_text(text, replace, submit).await,
            Self::Android(phone) => phone.type_text(&text, replace, submit).await,
        }
    }

    pub async fn press_button(&self, name: &str) -> Result<()> {
        match self {
            Self::Apple(phone) => phone.press_button(name).await,
            Self::Android(phone) => phone.press_button(name).await,
        }
    }

    pub async fn set_display(&self, display: Display) -> Result<&'static str> {
        match self {
            Self::Apple(_) if display == Display::KeptOff => {
                return Err(Error::Phone("Only Android phones can keep the display off indefinitely.".into()));
            }
            Self::Apple(phone) => phone.set_display(display == Display::On).await?,
            Self::Android(phone) => phone.set_display(display).await?,
        }
        Ok(match (self, display) {
            (Self::Apple(_), Display::On) => "The display is no longer dimmed.",
            (Self::Apple(_), _) => "The display is at its lowest brightness. iOS cannot turn it off.",
            (Self::Android(_), Display::On) => "The display is on.",
            (Self::Android(_), Display::Off) => "The display is off, and the phone is still unlocked.",
            (Self::Android(_), Display::KeptOff) => {
                "The display is off, and the phone stays awake and unlocked until it is turned on again, its power \
                 button is pressed or this session ends."
            }
        })
    }

    pub async fn launch_app(
        &self,
        app: String,
        restart: bool,
        options: HashMap<String, String>,
        arguments: Vec<String>,
    ) -> Result<Screen> {
        match self {
            Self::Apple(phone) => phone.launch_app(app, restart, options, arguments).await,
            Self::Android(phone) => phone.launch_app(&app, restart, &options, &arguments).await,
        }
    }

    pub async fn open_link(&self, link: String, app: Option<String>) -> Result<Screen> {
        match self {
            Self::Apple(phone) => phone.open_link(link, app).await,
            Self::Android(phone) => phone.open_link(&link, app.as_deref()).await,
        }
    }

    pub async fn list_apps(&self) -> Result<Vec<(String, String)>> {
        match self {
            Self::Apple(phone) => phone.list_apps().await,
            Self::Android(phone) => phone.list_apps().await,
        }
    }
}
