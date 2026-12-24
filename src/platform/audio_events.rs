//! What Windows reports about outputs and the apps that play on them.

use windows::core::{implement, Ref, Result, BOOL, GUID, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    eConsole, eRender, AudioSessionDisconnectReason, AudioSessionState, EDataFlow, ERole,
    IAudioSessionControl, IAudioSessionEvents, IAudioSessionEvents_Impl, IAudioSessionNotification,
    IAudioSessionNotification_Impl, IMMNotificationClient, IMMNotificationClient_Impl,
    DEVICE_STATE,
};

use super::worker::Outbox;

/// Marks the changes of this dock, which it does not need to hear of.
pub const OWN_CHANGE: GUID = GUID::from_u128(0x3b1c0f52_7d5e_4b0c_9a44_5e0d6a1f27c8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioEvent {
    /// Outputs have come or gone, or another one is in use.
    Outputs,
    /// Apps have come or gone, or have begun or stopped to play.
    Apps,
    /// Somebody else has changed the volume of an app.
    Volumes,
}

/// Hears about everything above. Windows calls it on its own threads.
#[implement(IMMNotificationClient, IAudioSessionNotification, IAudioSessionEvents)]
pub(super) struct AudioWatch(Box<dyn Fn(AudioEvent) + Send + Sync>);

impl AudioWatch {
    /// Turns every event into a request for a worker.
    pub fn new<R: Send + 'static>(outbox: Outbox<R>, request: fn(AudioEvent) -> R) -> Self {
        Self(Box::new(move |event| outbox.send(request(event))))
    }
}

impl AudioWatch_Impl {
    fn tell(&self, event: AudioEvent) -> Result<()> {
        (self.0)(event);
        Ok(())
    }
}

impl IMMNotificationClient_Impl for AudioWatch_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        self.tell(AudioEvent::Outputs)
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        self.tell(AudioEvent::Outputs)
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        self.tell(AudioEvent::Outputs)
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eConsole {
            return self.tell(AudioEvent::Outputs);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

impl IAudioSessionNotification_Impl for AudioWatch_Impl {
    fn OnSessionCreated(&self, _: Ref<IAudioSessionControl>) -> Result<()> {
        self.tell(AudioEvent::Apps)
    }
}

impl IAudioSessionEvents_Impl for AudioWatch_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, context: *const GUID) -> Result<()> {
        // SAFETY: null, or valid for the call.
        if unsafe { context.as_ref() } == Some(&OWN_CHANGE) {
            return Ok(());
        }
        self.tell(AudioEvent::Volumes)
    }
    fn OnChannelVolumeChanged(&self, _: u32, _: *const f32, _: u32, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnStateChanged(&self, _: AudioSessionState) -> Result<()> {
        self.tell(AudioEvent::Apps)
    }
    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> Result<()> {
        self.tell(AudioEvent::Apps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use windows::Win32::Media::Audio::{eCapture, eMultimedia};

    #[test]
    fn only_what_matters_is_passed_on() {
        let heard: Arc<Mutex<Vec<AudioEvent>>> = Arc::default();
        let ear = heard.clone();
        let watch = AudioWatch(Box::new(move |event| ear.lock().unwrap().push(event)));
        let devices: IMMNotificationClient = watch.into();
        let none = PCWSTR::null();
        let take = || std::mem::take(&mut *heard.lock().unwrap());
        // SAFETY: calls into our own object. It ignores the null strings.
        unsafe {
            for (flow, role, expected) in [
                (eRender, eConsole, vec![AudioEvent::Outputs]),
                (eRender, eMultimedia, vec![]),
                (eCapture, eConsole, vec![]),
            ] {
                devices.OnDefaultDeviceChanged(flow, role, none).unwrap();
                assert_eq!(take(), expected);
            }
            use windows::core::Interface;
            let apps: IAudioSessionEvents = devices.cast().unwrap();
            let stranger = GUID::from_u128(7);
            for (context, expected) in [
                (std::ptr::null(), vec![AudioEvent::Volumes]),
                (&stranger as *const GUID, vec![AudioEvent::Volumes]),
                (&OWN_CHANGE as *const GUID, vec![]),
            ] {
                apps.OnSimpleVolumeChanged(0.5, false, context).unwrap();
                assert_eq!(take(), expected);
            }
        }
    }
}
