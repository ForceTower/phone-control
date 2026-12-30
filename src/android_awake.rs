use std::{process::Stdio, time::Duration};

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout},
    time::{Instant, timeout},
};

use crate::{
    android::{HELPER, adb_command},
    error::{Error, Result},
    screen::ASLEEP,
};

const PATIENCE: Duration = Duration::from_secs(5 * 60);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

const RENEW: u8 = b'r';
const FELL_ASLEEP: i32 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Display {
    #[default]
    On,
    Off,
    // Until it is turned on, the power button is pressed or the connection ends.
    KeptOff,
}

#[derive(Default)]
pub struct KeepAwake {
    session: Option<Session>,
    display: Display,
    renewed: Option<Instant>,
}

struct Session {
    transport: String,
    process: Child,
    commands: ChildStdin,
    answers: Lines<BufReader<ChildStdout>>,
}

impl KeepAwake {
    pub async fn renew(&mut self, transport: &str) -> Result<()> {
        let ended = self.session.as_mut().and_then(|session| session.process.try_wait().ok().flatten());
        let is_connected = self.session.is_some() && ended.is_none();
        let fell_asleep = ended.is_some_and(|status| status.code() == Some(FELL_ASLEEP));
        let is_idle = self.renewed.is_some_and(|renewed| renewed.elapsed() > PATIENCE);
        self.display = display_after(self.display, is_connected, fell_asleep, is_idle);
        self.renewed = Some(Instant::now());

        if let Some(session) = self.session.as_mut().filter(|session| session.transport == transport)
            && is_connected
            && session.send(RENEW).await.is_ok()
        {
            return Ok(());
        }
        let session = self.session.insert(Session::start(transport)?);
        session.send(RENEW).await?;
        if self.display == Display::On { Ok(()) } else { session.set_display(self.display).await }
    }

    pub async fn set_display(&mut self, display: Display) -> Result<()> {
        let session = self.session.as_mut().ok_or_else(|| unavailable("the helper is not running"))?;
        session.set_display(display).await?;
        self.display = display;
        Ok(())
    }
}

// The helper turns the display back on by itself, and the server must not turn it off again after that.
fn display_after(display: Display, is_connected: bool, fell_asleep: bool, is_idle: bool) -> Display {
    let is_kept = display == Display::KeptOff && is_connected;
    if fell_asleep || (is_idle && !is_kept) { Display::On } else { display }
}

impl Session {
    fn start(transport: &str) -> Result<Self> {
        // Losing the connection sends SIGHUP, which would leave the display off and let the phone fall asleep.
        let helper = format!("trap '' HUP; CLASSPATH={HELPER} app_process / KeepAwake {}", PATIENCE.as_millis());
        let mut process = adb_command(&["-s", transport, "shell", &helper])?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(unavailable)?;
        let (Some(commands), Some(answers)) = (process.stdin.take(), process.stdout.take()) else {
            return Err(unavailable("the helper could not be reached"));
        };
        Ok(Self { transport: transport.into(), process, commands, answers: BufReader::new(answers).lines() })
    }

    async fn send(&mut self, command: u8) -> Result<()> {
        self.commands.write_all(&[command]).await.map_err(unavailable)?;
        self.commands.flush().await.map_err(unavailable)
    }

    async fn set_display(&mut self, display: Display) -> Result<()> {
        self.send(match display {
            Display::On => b'l',
            Display::Off => b'd',
            Display::KeptOff => b'k',
        })
        .await?;
        let answer =
            timeout(ANSWER_TIMEOUT, self.answers.next_line()).await.ok().and_then(|answer| answer.ok().flatten());
        check_answer(answer.as_deref().unwrap_or_default())
    }
}

// Runs on the phone by itself, so it goes on without this computer.
pub fn keep_dark() -> String {
    let stop = stop_keeping_dark();
    format!(
        "{stop}; rm -f {HELPER}.answer; trap '' HUP; \
         CLASSPATH={HELPER} setsid app_process / KeepAwake forever </dev/null >{HELPER}.answer 2>/dev/null & \
         for i in $(seq 40); do [ -s {HELPER}.answer ] && break; sleep 0.25; done; \
         cat {HELPER}.answer; rm -f {HELPER}.answer"
    )
}

pub fn light() -> String {
    format!("{}; CLASSPATH={HELPER} app_process / KeepAwake light", stop_keeping_dark())
}

pub fn stop_keeping_dark() -> String {
    // Anchored, because the shell running this command has the same words in its own arguments.
    "pkill -f '^app_process / KeepAwake forever' || true".into()
}

pub fn check_answer(answer: &str) -> Result<()> {
    match answer {
        "done" => Ok(()),
        "asleep" => Err(Error::Phone(ASLEEP.into())),
        _ => Err(unavailable("this Android version may not support it")),
    }
}

fn unavailable(reason: impl std::fmt::Display) -> Error {
    Error::Phone(format!("The phone's display could not be changed: {reason}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_that_came_back_on_stays_on() {
        let (idle, busy) = (true, false);
        assert_eq!(display_after(Display::Off, true, false, busy), Display::Off);
        assert_eq!(display_after(Display::Off, true, false, idle), Display::On);
        assert_eq!(display_after(Display::KeptOff, true, false, idle), Display::KeptOff);
        assert_eq!(display_after(Display::KeptOff, false, true, busy), Display::On);
        // Moving from USB to Wi-Fi also ends the connection, so only a long gap counts.
        assert_eq!(display_after(Display::KeptOff, false, false, busy), Display::KeptOff);
        assert_eq!(display_after(Display::KeptOff, false, false, idle), Display::On);
    }
}
