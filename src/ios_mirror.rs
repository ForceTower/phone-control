use std::time::Duration;

use idevice::{
    ReadWrite,
    core_device::{
        CallInfoBlob, DisplayServiceClient, build_screen_audio_offer, build_screen_video_offer,
        build_start_audio_parameters, build_start_video_parameters,
    },
    tcp::handle::{AdapterHandle, UdpSocketHandle},
};
use tokio::time::sleep;
use uuid::Uuid;

use crate::error::Result;

// What Apple's Device Hub announces; claiming more makes the phone refuse.
const SUPPORTED_FEATURES: u64 = 140;
const MAIN_DISPLAY: i64 = 1;
const AUDIO_SENDER_PORT: u16 = 50000;
const VIDEO_SENDER_PORT: u16 = 50001;
const SETTLE: Duration = Duration::from_millis(500);

// The picture is ignored: iOS drops keyboard input unless the screen is being mirrored.
pub struct Mirror {
    client: DisplayServiceClient<Box<dyn ReadWrite>>,
    _sockets: [UdpSocketHandle; 2],
}

impl Mirror {
    pub async fn open(mut client: DisplayServiceClient<Box<dyn ReadWrite>>, adapter: &AdapterHandle) -> Result<Self> {
        let audio = adapter.bind_udp(0).await?;
        let video = adapter.bind_udp(0).await?;
        let (receiver, sender) = (adapter.host_ip().to_string(), adapter.peer_ip().to_string());
        let session = Uuid::new_v4();
        let caller = CallInfoBlob {
            call_id: 0,
            client_version: 1,
            device_type: "Mac17,7".into(),
            framework_version: "2205.3.1".into(),
            os_version: "25F71".into(),
            device_name: None,
            audio_device_uid: None,
        };
        let call = || Uuid::new_v4().to_string().to_uppercase();

        // The phone only accepts video for a session that already has audio.
        client
            .start_media_stream(build_start_audio_parameters(
                &receiver,
                audio.local_port(),
                &sender,
                AUDIO_SENDER_PORT,
                build_screen_audio_offer(&call(), &caller)?,
                SUPPORTED_FEATURES,
                session,
            ))
            .await?;
        client
            .start_media_stream(build_start_video_parameters(
                &receiver,
                video.local_port(),
                &sender,
                VIDEO_SENDER_PORT,
                build_screen_video_offer(&call(), &caller, Uuid::new_v4().as_u128() as u32)?,
                SUPPORTED_FEATURES,
                MAIN_DISPLAY,
                session,
            ))
            .await?;
        sleep(SETTLE).await;
        Ok(Self { client, _sockets: [audio, video] })
    }

    pub async fn close(mut self) {
        let _ = self.client.stop_media_stream().await;
    }
}
