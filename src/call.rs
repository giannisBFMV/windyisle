//! Voice calls: which call app is using a microphone, how loud that is, and muting it.
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::core::{HSTRING, Interface, Result};

use crate::mixer::{describe, device_id, devices, is_audible, program_path};
use crate::sources::{Image, State};

pub const LEVELS: usize = 32;
/// Switching to another channel closes the microphone for a moment; that is still the same call.
const GAP: Duration = Duration::from_secs(5);
/// Other programs that record, such as games, clip recorders and browsers, are not calls.
const CALL_APPS: [&str; 9] =
    ["discord", "whatsapp", "ms-teams", "teams", "zoom", "telegram", "signal", "skype", "viber"];

#[derive(Clone, PartialEq)]
pub struct Call {
    /// Path of the program, as in `AppVolume`
    pub app: String,
    pub name: String,
    pub icon: Option<Arc<Image>>,
    /// The microphone it uses
    pub microphone: String,
    pub muted: bool,
    /// Muted with the island, which therefore has to unmute it after the call
    pub muted_here: bool,
}

/// A recording stream that runs now.
pub struct Recorder {
    pub microphone: String,
    pub process: u32,
}

/// Every running recording stream on every microphone.
pub fn recorders() -> Result<Vec<Recorder>> {
    unsafe {
        let microphones = devices()?.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let mut found = Vec::new();
        for i in 0..microphones.GetCount()? {
            let mut read = || -> Result<()> {
                let device = microphones.Item(i)?;
                let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
                let sessions = manager.GetSessionEnumerator()?;
                for j in 0..sessions.GetCount()? {
                    let session = sessions.GetSession(j)?;
                    if session.GetState()? == AudioSessionStateActive {
                        let process = session.cast::<IAudioSessionControl2>().and_then(|s| s.GetProcessId()).unwrap_or(0);
                        found.push(Recorder { microphone: device_id(&device)?, process });
                    }
                }
                Ok(())
            };
            let _ = read(); // a device that fails must not hide the others
        }
        Ok(found)
    }
}

fn is_call_app(path: &str) -> bool {
    let file = path.rsplit('\\').next().unwrap_or_default().to_lowercase();
    CALL_APPS.iter().any(|app| file.starts_with(app))
}

/// Keeps `Shared.call` up to date; called about once a second. `seen` is when the call was last noticed.
pub fn watch(state: &State, recorders: &[Recorder], seen: &mut Option<Instant>) {
    let old = state.lock().unwrap().call.clone();
    let recording = recorders.iter().find_map(|r| {
        let path = program_path(r.process).filter(|p| is_call_app(p))?;
        Some((path, &r.microphone))
    });
    // An app may close the microphone while you are muted in it, but you still hear the others.
    if recording.is_some() || old.as_ref().is_some_and(|o| is_audible(&o.app)) {
        *seen = Some(Instant::now());
    }
    let call = match (recording, old.clone()) {
        (Some((app, microphone)), Some(old)) if app == old.app && *microphone == old.microphone => Some(old),
        (Some((app, microphone)), old) => {
            let (name, icon) = describe(&app);
            // Someone who is muted stays muted when they change to another microphone.
            let muted_here = old.is_some_and(|o| o.app == app && o.muted_here && o.muted) && set_mute(microphone, true).is_ok();
            Some(Call { app, name, icon, microphone: microphone.clone(), muted: false, muted_here })
        }
        (None, old) => old.filter(|_| seen.is_some_and(|s| s.elapsed() < GAP)),
    };
    if let Some(old) = old
        && old.muted_here
        && call.as_ref().is_none_or(|c| c.microphone != old.microphone)
    {
        let _ = set_mute(&old.microphone, false); // unplugged, or already done by someone else
    }
    // Under the lock, so this cannot overwrite a click on the button with an older answer.
    let mut s = state.lock().unwrap();
    let pressed = s.call.as_ref().is_some_and(|c| c.muted_here);
    s.call = call.map(|mut c| {
        c.muted = is_muted(&c.microphone).unwrap_or(false);
        c.muted_here = c.muted && (c.muted_here || pressed);
        c
    });
}

/// The mute button. The card only ever shows what Windows reports back.
pub fn mute(state: &State, muted: bool) {
    let mut s = state.lock().unwrap();
    if let Some(call) = &mut s.call {
        let done = set_mute(&call.microphone, muted).is_ok();
        call.muted = is_muted(&call.microphone).unwrap_or(call.muted);
        call.muted_here = call.muted && (done && muted || call.muted_here);
    }
}

fn activate<T: Interface>(microphone: &str) -> Result<T> {
    unsafe { devices()?.GetDevice(&HSTRING::from(microphone))?.Activate(CLSCTX_ALL, None) }
}

fn is_muted(microphone: &str) -> Result<bool> {
    unsafe { Ok(activate::<IAudioEndpointVolume>(microphone)?.GetMute()?.as_bool()) }
}

fn set_mute(microphone: &str, muted: bool) -> Result<()> {
    unsafe { activate::<IAudioEndpointVolume>(microphone)?.SetMute(muted, std::ptr::null()) }
}

/// Reads how loud a microphone is without recording from it.
pub struct Meter {
    pub microphone: String,
    meter: IAudioMeterInformation,
}

impl Meter {
    pub fn open(microphone: &str) -> Option<Self> {
        Some(Self { microphone: microphone.to_string(), meter: activate(microphone).ok()? })
    }

    pub fn level(&self) -> f32 {
        loudness(unsafe { self.meter.GetPeakValue() }.unwrap_or(0.0))
    }
}

/// Ears hear in decibels: -50 dB and below is 0, full volume is 1.
fn loudness(peak: f32) -> f32 {
    (1.0 + 20.0 * peak.max(1e-6).log10() / 50.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    #[test]
    fn only_call_apps_count() {
        assert!(is_call_app(r"C:\Users\a\AppData\Local\Discord\app-1.0.9\Discord.exe"));
        assert!(is_call_app(r"C:\x\DiscordCanary.exe") && is_call_app("ms-teams.exe"));
        assert!(!is_call_app(r"C:\Discord\Medal.exe") && !is_call_app("chrome.exe") && !is_call_app(""));
    }

    #[test]
    fn speech_fills_most_of_the_meter() {
        assert_eq!((loudness(0.0), loudness(0.001), loudness(1.0)), (0.0, 0.0, 1.0));
        assert!((0.5..0.8).contains(&loudness(0.1)));
    }

    #[test]
    fn a_call_ends_after_the_gap() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
        let state = State::default();
        let call = Call {
            app: "gone.exe".into(), name: "Gone".into(), icon: None, microphone: "none".into(), muted: false, muted_here: false,
        };
        state.lock().unwrap().call = Some(call);
        let mut seen = Some(Instant::now());
        watch(&state, &[], &mut seen);
        assert!(state.lock().unwrap().call.is_some(), "switching channels");
        seen = Instant::now().checked_sub(GAP);
        // Something else that records, here this test, must not keep the call going.
        watch(&state, &[Recorder { microphone: "none".into(), process: std::process::id() }], &mut seen);
        assert!(state.lock().unwrap().call.is_none());
    }

    #[test]
    #[ignore = "mutes the default microphone for a moment, unless something is recording"]
    fn live_mute_and_meter() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
        let device = unsafe { devices().unwrap().GetDefaultAudioEndpoint(eCapture, eCommunications).unwrap() };
        let id = device_id(&device).unwrap();
        println!("level {}", Meter::open(&id).unwrap().level());
        let state = State::default();
        let running = recorders().unwrap();
        for r in &running {
            let path = program_path(r.process).unwrap_or_default();
            let meter = Meter::open(&r.microphone).unwrap();
            let level = (0..100).map(|_| { std::thread::sleep(Duration::from_millis(40)); meter.level() }).fold(0.0, f32::max);
            println!("recording: {} loudest {level:.2} audible {}", path.rsplit('\\').next().unwrap(), is_audible(&path));
        }
        watch(&state, &running, &mut None);
        println!("call: {:?}", state.lock().unwrap().call.as_ref().map(|c| (&c.name, c.icon.is_some(), c.muted)));
        let before = is_muted(&id).unwrap();
        if recorders().unwrap().is_empty() {
            set_mute(&id, !before).unwrap();
            let during = is_muted(&id);
            set_mute(&id, before).unwrap();
            assert_eq!(during.unwrap(), !before);
        } else {
            println!("in use, so not muted");
            set_mute(&id, before).unwrap();
        }
        assert_eq!(is_muted(&id).unwrap(), before);
    }
}
