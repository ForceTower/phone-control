use std::{borrow::Cow, time::Duration};

use idevice::{
    IdeviceError, ReadWrite, RsdService,
    dvt::message::{Aux, AuxValue, Message, MessageHeader, PayloadHeader},
};
use plist::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::{Instant, timeout_at},
};
use tokio_util::sync::CancellationToken;

use crate::{
    error::{Error, Result},
    ios_screen::parse_push,
    screen::Screen,
};

const TREE_TIMEOUT: Duration = Duration::from_secs(15);
const TREE_QUIET: Duration = Duration::from_millis(300);
const GOODBYE_TIMEOUT: Duration = Duration::from_millis(1500);

const HEADER_SIZE: usize = 32;
const PAYLOAD_HEADER_SIZE: usize = 16;

// The library's own message client never answers the phone's requests for a reply.
pub struct Accessibility {
    stream: Box<dyn ReadWrite>,
    received: Vec<u8>,
    sent: u32,
}

struct Incoming {
    identifier: u32,
    conversation: u32,
    expects_reply: bool,
    payload: Vec<u8>,
}

impl RsdService for Accessibility {
    fn rsd_service_name() -> Cow<'static, str> {
        "com.apple.accessibility.axAuditDaemon.remoteAXService".into()
    }

    async fn from_stream(stream: Box<dyn ReadWrite>) -> std::result::Result<Self, IdeviceError> {
        Ok(Self { stream, received: Vec::new(), sent: 0 })
    }
}

impl Accessibility {
    pub async fn read_screen(mut self, stopping: &CancellationToken) -> Result<Screen> {
        self.ask(true).await?;
        let screen = tokio::select! {
            screen = self.latest_screen() => screen,
            () = stopping.cancelled() => Err(Error::Phone("The server is stopping.".into())),
        };
        // Unless told goodbye, the phone keeps rebuilding the tree and its UI stutters. It answers by hanging up.
        let deadline = Instant::now() + GOODBYE_TIMEOUT;
        if self.ask(false).await.is_ok() {
            while let Ok(Ok(_)) = timeout_at(deadline, self.next()).await {}
        }
        screen
    }

    async fn latest_screen(&mut self) -> Result<Screen> {
        let deadline = Instant::now() + TREE_TIMEOUT;
        let mut latest: Option<Screen> = None;
        loop {
            let is_complete = latest.as_ref().is_some_and(|screen| screen.complete);
            let wait = if is_complete { deadline.min(Instant::now() + TREE_QUIET) } else { deadline };
            let Ok(message) = timeout_at(wait, self.next()).await else { break };
            if let Some(screen) = message?.arguments().iter().find_map(|argument| parse_push(argument)) {
                latest = Some(screen);
            }
        }
        latest.ok_or_else(|| {
            Error::Phone("The device sent no accessibility information. Take a screenshot instead.".into())
        })
    }

    async fn ask(&mut self, wanted: bool) -> Result<()> {
        self.sent += 1;
        let request = Message::new(
            MessageHeader::new(0, 1, self.sent, 0, 0, !wanted),
            PayloadHeader::method_invocation(),
            Some(Aux::from_values(vec![AuxValue::archived_value(wanted)])),
            Some(Value::String("clientNeedsAccessibility:".into())),
        );
        self.send(request).await
    }

    async fn next(&mut self) -> Result<Incoming> {
        loop {
            if let Some(message) = take_message(&mut self.received) {
                if message.expects_reply {
                    let header = MessageHeader::new(0, 1, message.identifier, message.conversation + 1, 0, false);
                    self.send(Message::new(header, PayloadHeader::new(), None, None)).await?;
                }
                return Ok(message);
            }
            if self.stream.read_buf(&mut self.received).await? == 0 {
                return Err(Error::Connection("it closed the accessibility service".into()));
            }
        }
    }

    async fn send(&mut self, message: Message) -> Result<()> {
        self.stream.write_all(&message.serialize()).await?;
        Ok(self.stream.flush().await?)
    }
}

impl Incoming {
    fn arguments(&self) -> Vec<Vec<u8>> {
        let size = self.payload.get(4..8).map_or(0, |size| number(size) as usize);
        let arguments = self.payload.get(PAYLOAD_HEADER_SIZE..PAYLOAD_HEADER_SIZE + size).unwrap_or_default();
        let values = Aux::from_bytes(arguments.to_vec()).map(|arguments| arguments.values).unwrap_or_default();
        values
            .into_iter()
            .filter_map(|value| if let AuxValue::Array(bytes) = value { Some(bytes) } else { None })
            .collect()
    }
}

fn take_message(received: &mut Vec<u8>) -> Option<Incoming> {
    let mut position = 0;
    let mut payload = Vec::new();
    loop {
        let header = received.get(position..position + HEADER_SIZE)?;
        let short = |at: usize| u16::from_le_bytes([header[at], header[at + 1]]);
        let (fragment, fragments) = (short(8), short(10));
        let [length, identifier, conversation, expects_reply] = [12, 16, 20, 28].map(|at| number(&header[at..at + 4]));
        position += HEADER_SIZE;
        // The first of several fragments is only a header.
        if fragments > 1 && fragment == 0 {
            continue;
        }
        payload.extend_from_slice(received.get(position..position + length as usize)?);
        position += length as usize;
        if fragment + 1 >= fragments {
            received.drain(..position);
            return Some(Incoming { identifier, conversation, expects_reply: expects_reply == 1, payload });
        }
    }
}

fn number(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("four bytes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(fragment: u16, fragments: u16, length: u32) -> Vec<u8> {
        let mut bytes = [0x1F3D_5B79_u32, 32].map(u32::to_le_bytes).concat();
        bytes.extend([fragment, fragments].map(u16::to_le_bytes).concat());
        bytes.extend([length, 7, 0, 0, 1].map(u32::to_le_bytes).concat());
        bytes
    }

    #[test]
    fn waits_for_the_whole_message() {
        let message = [header(0, 1, 3), vec![1, 2, 3]].concat();
        for end in 0..message.len() {
            let mut received = message[..end].to_vec();
            assert!(take_message(&mut received).is_none());
            assert_eq!(received.len(), end);
        }
        let mut received = [message.as_slice(), &[9]].concat();
        let taken = take_message(&mut received).unwrap();
        assert_eq!((taken.payload, taken.identifier, taken.expects_reply), (vec![1, 2, 3], 7, true));
        assert_eq!(received, [9]);
    }

    #[test]
    fn joins_fragments() {
        let mut received = [header(0, 3, 4), header(1, 3, 2), vec![1, 2], header(2, 3, 2), vec![3, 4]].concat();
        assert_eq!(take_message(&mut received).unwrap().payload, [1, 2, 3, 4]);
        assert!(received.is_empty());
    }

    #[tokio::test]
    async fn answers_messages_that_expect_it() {
        let (mut phone, stream) = tokio::io::duplex(1024);
        let mut service = Accessibility::from_stream(Box::new(stream)).await.unwrap();
        phone.write_all(&[header(0, 1, 16), vec![0; 16]].concat()).await.unwrap();
        service.next().await.unwrap();
        let mut answer = [0; HEADER_SIZE];
        phone.read_exact(&mut answer).await.unwrap();
        assert_eq!((number(&answer[16..20]), number(&answer[20..24]), number(&answer[28..32])), (7, 1, 0));
    }
}
