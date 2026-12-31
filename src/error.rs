use std::{fmt, sync::LazyLock};

use idevice::{IdeviceError, core_device::CoreDeviceError};
use regex::Regex;

const DETAIL_LIMIT: usize = 300;

static REASON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#""NSLocalizedFailureReason": String\("((?:[^"\\]|\\.)*)"\)"#).expect("valid pattern")
});
static DESCRIPTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#""(?:NSLocalizedDescription|NSDebugDescription)": String\("((?:[^"\\]|\\.)*)"\)"#)
        .expect("valid pattern")
});

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Phone(String),
    // Kept apart because an action before it may have worked.
    Unreadable(String),
    // Kept apart from the rest because the connection has to be opened again.
    Connection(String),
}

impl Error {
    // For a read that has to work before an action can start.
    pub fn before_action(self) -> Self {
        match self {
            Self::Unreadable(reason) => Self::Phone(format!("Nothing was done yet. {}", Self::Unreadable(reason))),
            other => other,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Phone(message) => formatter.write_str(message),
            Self::Unreadable(reason) => {
                write!(formatter, "The screen could not be read, so take a screenshot instead. {reason}")
            }
            Self::Connection(detail) => write!(
                formatter,
                "The connection to the device failed: {detail}. An action may still have gone through, so read the \
                 screen before repeating it. If it keeps failing, check that the device is connected, unlocked and in \
                 Developer Mode."
            ),
        }
    }
}

impl From<IdeviceError> for Error {
    fn from(error: IdeviceError) -> Self {
        match error {
            IdeviceError::CoreDevice(CoreDeviceError::DeviceError(detail)) => {
                Self::Phone(format!("The device refused: {}", reason(&detail)))
            }
            error => Self::Connection(error.to_string()),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Connection(error.to_string())
    }
}

// The crate only hands over the device's error as debug text, with kilobytes of raw data in it.
fn reason(detail: &str) -> String {
    match REASON.captures(detail).or_else(|| DESCRIPTION.captures(detail)) {
        Some(found) => found[1].replace("\\\"", "\""),
        None => detail.chars().take(DETAIL_LIMIT).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_reason_a_device_gives() {
        let failure = r#""NSLocalizedFailureReason": String("The app \"x\" is not installed.")"#;
        let description = r#""NSLocalizedDescription": String("The application failed to launch.")"#;
        let both = format!("Dictionary({{\"code\": Integer(1), {description}, {failure}}})");
        assert_eq!(reason(&both), "The app \"x\" is not installed.");
        assert_eq!(reason(description), "The application failed to launch.");
        assert_eq!(reason(&"9, ".repeat(1000)).len(), DETAIL_LIMIT);
    }
}
