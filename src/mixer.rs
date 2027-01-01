//! Volume of every app that has sound open, like the Windows volume mixer.
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, S_OK};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::Win32::UI::Shell::{
    IShellItem2, SHCreateItemFromParsingName, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_PIDL, SHGetFileInfoW,
    SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::DestroyIcon;
use windows::core::{GUID, HRESULT, HSTRING, Interface, PCWSTR, PWSTR, Result};

use crate::call::{self, LEVELS, Meter};
use crate::sources::{Image, State};

#[derive(Clone, PartialEq)]
pub struct AppVolume {
    /// Path of the program; empty for Windows' own sounds
    pub id: String,
    pub name: String,
    pub icon: Option<Arc<Image>>,
    pub level: f32,
    pub muted: bool,
}

/// A device that plays sound.
#[derive(Clone, PartialEq)]
pub struct Output {
    pub id: String,
    pub name: String,
    pub current: bool,
}

pub enum MixerCommand {
    /// Whether volumes and the microphone's level are on screen; nothing is read while they are not
    Watch { apps: bool, microphone: bool },
    Level(String, f32),
    Mute(String, bool),
    /// Makes this device the default
    Output(String),
    MuteMicrophone(bool),
}

pub fn run(state: &State, commands: Receiver<MixerCommand>) {
    let mut known = HashMap::new();
    let mut calls_device = None;
    let (mut watching, mut listening) = (false, false);
    let (mut meter, mut last): (Option<Meter>, _) = (None, Instant::now());
    loop {
        let wait = Duration::from_millis(if listening { 40 } else if watching { 300 } else { 3_600_000 });
        let mut due = last.elapsed() > Duration::from_millis(290);
        match commands.recv_timeout(wait) {
            Ok(first) => {
                due = true;
                // While a slider moves, only its last position matters.
                let mut levels = HashMap::new();
                for command in std::iter::once(first).chain(commands.try_iter()) {
                    match command {
                        MixerCommand::Watch { apps, microphone } => (watching, listening) = (apps, microphone),
                        MixerCommand::MuteMicrophone(muted) => call::mute(state, muted),
                        MixerCommand::Level(id, level) => drop(levels.insert(id, level)),
                        MixerCommand::Output(id) => drop(switch_output(&id, &mut calls_device)), // the card then shows the old one
                        MixerCommand::Mute(id, muted) => change(&id, |v| unsafe { v.SetMute(muted, std::ptr::null()) }),
                    }
                }
                for (id, level) in levels {
                    change(&id, |v| unsafe {
                        v.SetMasterVolume(level, std::ptr::null())?;
                        v.SetMute(false, std::ptr::null()) // as Windows does when a slider is moved
                    });
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if listening {
            let microphone = state.lock().unwrap().call.as_ref().map(|c| c.microphone.clone());
            if microphone != meter.as_ref().map(|m| m.microphone.clone()) {
                meter = microphone.and_then(|m| Meter::open(&m));
            }
            let level = meter.as_ref().map_or(0.0, Meter::level);
            let mut s = state.lock().unwrap();
            s.levels.rotate_left(1);
            *s.levels.last_mut().unwrap() = level;
        } else if meter.take().is_some() {
            state.lock().unwrap().levels = [0.0; LEVELS];
        }
        if watching && due {
            last = Instant::now();
            let (apps, outputs) = (read(&mut known), outputs().unwrap_or_default());
            let mut s = state.lock().unwrap();
            (s.apps, s.outputs) = (Some(apps), outputs);
        }
    }
}

pub fn devices() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

pub fn device_id(device: &IMMDevice) -> Result<String> {
    unsafe {
        let raw = device.GetId()?;
        let id = raw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(raw.0 as _));
        Ok(id)
    }
}

fn outputs() -> Result<Vec<Output>> {
    const FRIENDLY_NAME: PROPERTYKEY =
        PROPERTYKEY { fmtid: GUID::from_u128(0xA45C254E_DF1C_4EFD_8020_67D146A850E0), pid: 14 };
    unsafe {
        let devices = devices()?;
        let default = devices.GetDefaultAudioEndpoint(eRender, eMultimedia).and_then(|d| device_id(&d)).unwrap_or_default();
        let all = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let read = |i| -> Result<Output> {
            let device = all.Item(i)?;
            let id = device_id(&device)?;
            let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&FRIENDLY_NAME)?.to_string();
            Ok(Output { current: id == default, name, id })
        };
        Ok((0..all.GetCount()?).filter_map(|i| read(i).ok()).collect())
    }
}

/// Windows has no documented way to change the default device. This is the interface its own sound
/// settings use; every audio switcher relies on it, unchanged since Windows 7.
#[windows_core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: windows_core::IUnknown {
    // Only there to put set_default_endpoint in the right place; never called.
    fn unused0(&self) -> HRESULT;
    fn unused1(&self) -> HRESULT;
    fn unused2(&self) -> HRESULT;
    fn unused3(&self) -> HRESULT;
    fn unused4(&self) -> HRESULT;
    fn unused5(&self) -> HRESULT;
    fn unused6(&self) -> HRESULT;
    fn unused7(&self) -> HRESULT;
    fn unused8(&self) -> HRESULT;
    fn unused9(&self) -> HRESULT;
    fn set_default_endpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}

/// Whether someone chose this device for calls apart from the one for everything else. Remembers it, because
/// after switching to that very device the two look the same.
fn is_own_choice(media: &str, calls: &str, chosen: &mut Option<String>) -> bool {
    if media != calls {
        *chosen = Some(calls.to_string());
    }
    chosen.as_deref() == Some(calls)
}

fn switch_output(id: &str, calls_device: &mut Option<String>) -> Result<()> {
    const POLICY_CONFIG: GUID = GUID::from_u128(0x870AF99C_171D_4F9E_AF0D_E63DF40C2BC9);
    unsafe {
        let devices = devices()?;
        let default = |role| devices.GetDefaultAudioEndpoint(eRender, role).and_then(|d| device_id(&d));
        let keep_calls = is_own_choice(&default(eMultimedia)?, &default(eCommunications)?, calls_device);
        let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
        let id = HSTRING::from(id);
        for role in [eConsole, eMultimedia, eCommunications] {
            if role != eCommunications || !keep_calls {
                policy.set_default_endpoint(PCWSTR(id.as_ptr()), role).ok()?;
            }
        }
        Ok(())
    }
}

/// Apps with several windows or processes, such as browsers, have several sessions.
fn change(id: &str, set: impl Fn(&ISimpleAudioVolume) -> Result<()>) {
    for (_, volume) in sessions().iter().filter(|(path, _)| path == id) {
        let _ = set(volume); // the app may have closed just now
    }
}

/// Whether this program is playing a sound stream right now.
pub fn is_audible(id: &str) -> bool {
    let active = |v: &ISimpleAudioVolume| unsafe { v.cast::<IAudioSessionControl>()?.GetState() };
    sessions().iter().any(|(path, v)| path == id && active(v).is_ok_and(|s| s == AudioSessionStateActive))
}

fn read(known: &mut HashMap<String, (String, Option<Arc<Image>>)>) -> Vec<AppVolume> {
    let mut apps: Vec<AppVolume> = Vec::new();
    for (id, volume) in sessions() {
        if apps.iter().any(|a| a.id == id) {
            continue;
        }
        let (Ok(level), Ok(muted)) = (unsafe { volume.GetMasterVolume() }, unsafe { volume.GetMute() }) else { continue };
        let (name, icon) = known.entry(id.clone()).or_insert_with(|| describe(&id)).clone();
        apps.push(AppVolume { id, name, icon, level, muted: muted.as_bool() });
    }
    // Windows' own sounds go last; the rest keeps a steady order.
    apps.sort_by_cached_key(|a| (a.id.is_empty(), a.name.to_lowercase()));
    apps
}

/// Program path and volume of every open audio session on every output.
fn sessions() -> Vec<(String, ISimpleAudioVolume)> {
    let mut found = Vec::new();
    let Ok(outputs) = devices().and_then(|d| unsafe { d.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }) else { return found };
    for i in 0..unsafe { outputs.GetCount() }.unwrap_or(0) {
        let mut read = || -> Result<()> {
            unsafe {
                let manager: IAudioSessionManager2 = outputs.Item(i)?.Activate(CLSCTX_ALL, None)?;
                let sessions = manager.GetSessionEnumerator()?;
                for j in 0..sessions.GetCount()? {
                    let Ok(session) = sessions.GetSession(j).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
                    if session.GetState()? == AudioSessionStateExpired {
                        continue;
                    }
                    let id = match session.IsSystemSoundsSession() {
                        S_OK => Some(String::new()),
                        // The island listens to the sound for its spectrum, which also counts as a session.
                        _ => session.GetProcessId().ok().filter(|p| *p != std::process::id()).and_then(program_path),
                    };
                    if let (Some(id), Ok(volume)) = (id, session.cast()) {
                        found.push((id, volume));
                    }
                }
                Ok(())
            }
        };
        let _ = read(); // an output that fails must not hide the others
    }
    found
}

pub fn program_path(process: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let (mut path, mut length) = ([0u16; 1024], 1024);
        let result = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length);
        let _ = CloseHandle(handle);
        result.ok().map(|_| String::from_utf16_lossy(&path[..length as usize]))
    }
}

/// The name Task Manager shows, and the program's icon.
pub fn describe(path: &str) -> (String, Option<Arc<Image>>) {
    if path.is_empty() {
        return ("System sounds".into(), None);
    }
    let file = std::path::Path::new(path).file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let description = || -> Result<String> {
        const FILE_DESCRIPTION: PROPERTYKEY =
            PROPERTYKEY { fmtid: GUID::from_u128(0x0CEF7D53_FA64_11D1_A203_0000F81FEDEE), pid: 3 };
        unsafe {
            let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
            let raw = item.GetString(&FILE_DESCRIPTION)?;
            let text = raw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(raw.0 as _));
            Ok(text.trim().to_string())
        }
    };
    let name = description().ok().filter(|d| !d.is_empty()).unwrap_or(file);
    (name, icon(path).ok().map(Arc::new))
}

/// The icon of an app that Windows only names by its id, which for some apps is just the file name.
pub fn app_icon(id: &str) -> Option<Arc<Image>> {
    let is_it = |path: &str| path.rsplit('\\').next().is_some_and(|file| file.eq_ignore_ascii_case(id));
    let path = crate::app_link(id).or_else(|| sessions().into_iter().map(|s| s.0).find(|p| is_it(p)))?;
    icon(&path).ok().map(Arc::new)
}

/// `path` may also be a place in the shell, such as an installed app.
fn icon(path: &str) -> Result<Image> {
    // Windows can fail to find an icon while another thread is asking for one.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock();
    unsafe {
        let mut info = SHFILEINFOW::default();
        let size = size_of::<SHFILEINFOW>() as u32;
        let flags = SHGFI_PIDL | SHGFI_ICON | SHGFI_LARGEICON;
        let mut item = std::ptr::null_mut();
        SHParseDisplayName(&HSTRING::from(path), None, &mut item, 0, None)?;
        SHGetFileInfoW(PCWSTR(item as _), FILE_FLAGS_AND_ATTRIBUTES(0), Some(&mut info), size, flags);
        CoTaskMemFree(Some(item as _));
        let read = || {
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_ALL)?;
            let bitmap = wic.CreateBitmapFromHICON(info.hIcon)?;
            let converter = wic.CreateFormatConverter()?;
            converter.Initialize(
                &bitmap, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom,
            )?;
            let (mut width, mut height) = (0, 0);
            bitmap.GetSize(&mut width, &mut height)?;
            let mut pixels = vec![0; (width * height * 4) as usize];
            converter.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
            Ok(Image { width, height, pixels })
        };
        let image = read();
        let _ = DestroyIcon(info.hIcon);
        image
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    #[test]
    fn a_separate_device_for_calls_is_kept() {
        let mut chosen = None;
        assert!(is_own_choice("speakers", "headset", &mut chosen)); // now switching to the headset
        assert!(is_own_choice("headset", "headset", &mut chosen)); // and back: calls stay on the headset
        assert!(!is_own_choice("tv", "tv", &mut chosen), "both changed in Windows");
        assert!(!is_own_choice("speakers", "speakers", &mut None), "one device for everything");
    }

    #[test]
    #[ignore = "reads this PC's audio sessions; changes nothing"]
    fn live_mixer() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
        let mut known = HashMap::new();
        read(&mut known);
        let start = std::time::Instant::now();
        let apps = read(&mut known);
        println!("read in {:?}", start.elapsed());
        for a in &apps {
            println!("{} {:.0}% muted {} icon {}", a.name, a.level * 100.0, a.muted, a.icon.is_some());
            // Writing the level it already has goes through the same path as the slider.
            change(&a.id, |v| unsafe { v.SetMasterVolume(a.level, std::ptr::null()) });
        }
        assert!(read(&mut known) == apps);

        let before = outputs().unwrap();
        for o in &before {
            println!("output {} {}", o.name, if o.current { "(current)" } else { "" });
        }
        // Choosing the current device changes nothing, but proves that Windows accepts the call.
        switch_output(&before.iter().find(|o| o.current).unwrap().id, &mut None).unwrap();
        assert!(outputs().unwrap() == before);
    }
}
