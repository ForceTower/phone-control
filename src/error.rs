use std::fmt;

use idevice::IdeviceError;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Phone(String),
    // Kept apart from the rest because the connection has to be opened again.
    Connection(String),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Phone(message) => formatter.write_str(message),
            Self::Connection(detail) => write!(
                formatter,
                "The device did not complete that: {detail}. \
                 Check that it is connected by USB, unlocked and in Developer Mode."
            ),
        }
    }
}

impl From<IdeviceError> for Error {
    fn from(error: IdeviceError) -> Self {
        Self::Connection(error.to_string())
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Connection(error.to_string())
    }
}
