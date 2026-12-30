use std::{process::Stdio, time::Duration};

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout},
    time::{Instant, timeout},
};

use crate::{
    android::{HELPER, adb_command},
    error::{Error, Result},
};

const PATIENCE: Duration = Duration::from_secs(5 * 60);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

const RENEW: u8 = b'r';
const DARK: u8 = b'd';
const LIT: u8 = b'l';

#[derive(Default)]
pub struct KeepAwake {
    session: Option<Session>,
    is_dark: bool,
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
        // The helper turns the display back on after this long, and it should then stay on.
        if self.renewed.is_some_and(|renewed| renewed.elapsed() > PATIENCE) {
            self.is_dark = false;
        }
        self.renewed = Some(Instant::now());
        if let Some(session) = self.session.as_mut().filter(|session| session.transport == transport)
            && matches!(session.process.try_wait(), Ok(None))
            && session.send(RENEW).await.is_ok()
        {
            return Ok(());
        }
        let session = self.session.insert(Session::start(transport)?);
        session.send(RENEW).await?;
        if self.is_dark { session.set_display(false).await } else { Ok(()) }
    }

    pub async fn set_display(&mut self, on: bool) -> Result<()> {
        let session = self.session.as_mut().ok_or_else(|| unavailable("the helper is not running"))?;
        session.set_display(on).await?;
        self.is_dark = !on;
        Ok(())
    }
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

    async fn set_display(&mut self, on: bool) -> Result<()> {
        self.send(if on { LIT } else { DARK }).await?;
        match timeout(ANSWER_TIMEOUT, self.answers.next_line()).await {
            Ok(Ok(Some(answer))) if answer == "done" => Ok(()),
            Ok(Ok(Some(answer))) if answer == "asleep" => {
                Err(Error::Phone("The phone is asleep. Wake it with press_button lock.".into()))
            }
            _ => Err(unavailable("this Android version may not support it")),
        }
    }
}

fn unavailable(reason: impl std::fmt::Display) -> Error {
    Error::Phone(format!("The phone's display could not be changed: {reason}."))
}
