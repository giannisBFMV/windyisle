//! Background threads that watch the system and publish into `Shared`.
use std::collections::{HashMap, HashSet};
use std::f32::consts::TAU;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{sleep, spawn};
use std::time::{Duration, Instant};

use windows::Foundation::TimeSpan;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as SessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
use windows::UI::Notifications::{NotificationKinds, UserNotification};
use windows::Win32::Foundation::{FILETIME, GENERIC_READ};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::{
    IMFSensorActivitiesReport, IMFSensorActivitiesReportCallback, IMFSensorActivitiesReportCallback_Impl,
    IMFSensorActivityMonitor, MF_VERSION, MFCreateSensorActivityMonitor, MFSTARTUP_LITE, MFStartup,
};
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2};
use windows::Win32::System::Com::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{
    GetSystemTimeAsFileTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::System::WinRT::CreateStreamOverRandomAccessStream;
use windows::core::{HSTRING, Interface, Result, implement, w};

use crate::call::{self, Call, LEVELS};
use crate::mice::{Battery, read_battery};
use crate::mixer::{self, AppVolume, MixerCommand, Output};
use crate::weather::{self, Found, Place, Weather, WeatherCommand};

const ART_SIZE: u32 = 160;
pub const BANDS: usize = 5;

/// An app whose playback Windows lets others control.
#[derive(Clone, PartialEq)]
pub struct Player {
    pub id: String,
    pub icon: Option<Arc<Image>>,
    /// Whether it is the one on the song card
    pub current: bool,
}

#[derive(Clone, PartialEq)]
pub enum Toast {
    Volume { level: f32, muted: bool },
    Battery { percent: u8, charging: bool },
    Lock { name: &'static str, on: bool },
    /// `quiet` when it came during Do Not Disturb
    /// `id` is what Windows calls the app that sent it, if known
    Notice { app: String, title: String, body: String, quiet: bool, id: String },
    /// The countdown ended; holds its length
    TimeUp(u32),
    Copied(String),
}

pub enum MediaCommand {
    Previous,
    Toggle,
    Next,
    Seek(f64),
    /// Puts this player on the card
    Select(String),
}

/// Premultiplied BGRA.
#[derive(PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Clone, Default, PartialEq)]
pub struct Media {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub art: Option<Arc<Image>>,
}

#[derive(Clone, Default, PartialEq)]
pub struct Shared {
    pub media: Option<Media>,
    pub players: Vec<Player>,
    /// Set by the window: the song card is on screen
    pub song_open: bool,
    pub bands: [f32; BANDS],
    pub cpu: f32,
    pub gpu: f32,
    /// Bytes per second
    pub download: f64,
    pub upload: f64,
    pub memory: f32,
    pub battery: Option<(u8, bool)>,
    pub wireless_mouse: bool,
    pub mouse: Option<Battery>,
    pub weather: Option<Weather>,
    pub weather_failed: bool,
    pub found: Option<Found>,
    pub microphone: bool,
    pub camera: bool,
    /// Read while the mixer card is open; None until then
    pub apps: Option<Vec<AppVolume>>,
    pub outputs: Vec<Output>,
    pub call: Option<Call>,
    /// How loud the call's microphone was lately, newest last; read while the card is open
    pub levels: [f32; LEVELS],
    pub toasts: Vec<Toast>,
}

pub type State = Arc<Mutex<Shared>>;

pub fn start(
    state: &State, commands: Receiver<MediaCommand>, weather: Receiver<WeatherCommand>, place: Option<Place>,
    mixer: Receiver<MixerCommand>,
) {
    let s = state.clone();
    spawn(move || {
        init_com();
        mixer::run(&s, mixer);
    });
    let s = state.clone();
    spawn(move || system_thread(&s));
    let s = state.clone();
    spawn(move || media_thread(&s, commands));
    let s = state.clone();
    spawn(move || notification_thread(&s));
    let s = state.clone();
    spawn(move || mouse_thread(&s));
    let s = state.clone();
    spawn(move || {
        init_com();
        weather::run(&s, weather, place);
    });
    let s = state.clone();
    spawn(move || {
        init_com();
        loop {
            if is_playing(&s) {
                // Errors mean the device went away; the next round reopens the new default.
                let _ = capture_spectrum(&s);
                s.lock().unwrap().bands = [0.0; BANDS];
            }
            sleep(Duration::from_millis(300));
        }
    });
}

fn init_com() {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().expect("COM") }
}

fn is_playing(state: &State) -> bool {
    state.lock().unwrap().media.as_ref().is_some_and(|m| m.playing)
}

// ---------- volume, battery, CPU, memory, privacy ----------

fn default_output() -> Result<(IMMDevice, String)> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
        let raw = device.GetId()?;
        let id = raw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(raw.0 as _));
        Ok((device, id))
    }
}

fn read_volume(volume: &IAudioEndpointVolume) -> Result<(f32, bool)> {
    unsafe { Ok((volume.GetMasterVolumeLevelScalar()?, volume.GetMute()?.as_bool())) }
}

fn battery() -> Option<(u8, bool)> {
    let mut p = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut p).ok()? };
    // 128 = no battery, 255 = unknown
    (p.BatteryFlag & 128 == 0 && p.BatteryLifePercent <= 100)
        .then_some((p.BatteryLifePercent, p.ACLineStatus == 1))
}

/// A toast is due when the charger is plugged in or out, or when charge drops past 20% or 10%.
fn battery_toast(old: (u8, bool), new: (u8, bool)) -> bool {
    old.1 != new.1 || (!new.1 && [20, 10].iter().any(|&limit| old.0 > limit && new.0 <= limit))
}

// The registry's privacy records (CapabilityAccessManager) are not used for the two dots: newer
// Windows builds stopped updating them, and crashed apps stay "in use" there for good.

/// Windows calls this whenever an app starts or stops a camera.
#[implement(IMFSensorActivitiesReportCallback)]
struct CameraWatcher(State);

impl IMFSensorActivitiesReportCallback_Impl for CameraWatcher_Impl {
    fn OnActivitiesReport(&self, report: Option<&IMFSensorActivitiesReport>) -> Result<()> {
        let Some(report) = report else { return Ok(()) };
        let mut streaming = false;
        unsafe {
            for i in 0..report.GetCount()? {
                let camera = report.GetActivityReport(i)?;
                for j in 0..camera.GetProcessCount()? {
                    streaming |= camera.GetProcessActivity(j)?.GetStreamingState()?.as_bool();
                }
            }
        }
        self.0.lock().unwrap().camera = streaming;
        Ok(())
    }
}

/// Watches for as long as the returned monitor is kept.
fn watch_cameras(state: &State) -> Result<IMFSensorActivityMonitor> {
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
        let callback: IMFSensorActivitiesReportCallback = CameraWatcher(state.clone()).into();
        let monitor = MFCreateSensorActivityMonitor(&callback)?;
        monitor.Start()?;
        Ok(monitor)
    }
}

fn cpu_times() -> (u64, u64) {
    let ticks = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    let (mut idle, mut kernel, mut user) = Default::default();
    let _ = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) };
    (ticks(idle), ticks(kernel) + ticks(user)) // kernel time includes idle time
}

/// Opens a query for the 3D, video and compute load of every process on every GPU engine.
fn open_gpu_query() -> Option<(isize, isize)> {
    let (mut query, mut counter) = (0, 0);
    unsafe {
        let path = w!(r"\GPU Engine(*)\Utilization Percentage");
        (PdhOpenQueryW(None, 0, &mut query) == 0
            && PdhAddEnglishCounterW(query, path, 0, &mut counter) == 0
            && PdhCollectQueryData(query) == 0)
            .then_some((query, counter))
    }
}

fn read_gpu((query, counter): (isize, isize)) -> Option<f32> {
    unsafe {
        PdhCollectQueryData(query);
        let (mut bytes, mut count) = (0, 0);
        PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, None);
        // The names are stored behind the items, so the buffer is larger than `count` items.
        let size = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let mut items = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); bytes as usize / size + 1];
        if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, Some(items.as_mut_ptr())) != 0 {
            return None;
        }
        let loads = items[..count as usize]
            .iter()
            .filter(|i| i.FmtValue.CStatus <= 1) // valid or new data
            .filter_map(|i| Some((i.szName.to_string().ok()?, i.FmtValue.Anonymous.doubleValue)));
        Some(busiest_engine(loads))
    }
}

/// Like Task Manager: add up each engine's processes, then show the busiest engine.
fn busiest_engine(loads: impl Iterator<Item = (String, f64)>) -> f32 {
    let mut engines = HashMap::new();
    for (name, load) in loads {
        // pid_1234_luid_0x0_0x1_phys_0_eng_0_engtype_3D
        let engine = name.find("luid").map_or(name.clone(), |i| name[i..].to_string());
        *engines.entry(engine).or_insert(0.0) += load;
    }
    (engines.into_values().fold(0.0, f64::max) / 100.0).min(1.0) as f32
}

/// Total bytes received and sent by the physical network adapters.
fn network_bytes() -> (u64, u64) {
    unsafe {
        let mut table = std::ptr::null_mut();
        if GetIfTable2(&mut table).is_err() {
            return (0, 0);
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        // Bit 0 marks real hardware, which leaves out VPNs and filters that would count traffic twice.
        let real = rows.iter().filter(|r| r.InterfaceAndOperStatusFlags._bitfield & 1 != 0);
        let total = real.fold((0, 0), |t, r| (t.0 + r.InOctets, t.1 + r.OutOctets));
        FreeMibTable(table as _);
        total
    }
}

impl Shared {
    pub fn watch_mouse(&mut self, on: bool) {
        self.wireless_mouse = on;
        self.mouse = None;
    }
}

fn mouse_thread(state: &State) {
    let mut asked = None; // when the mouse was last asked; None while the option is off
    let mut answered = Instant::now();
    loop {
        if !state.lock().unwrap().wireless_mouse {
            asked = None;
        } else if asked.is_none_or(|t: Instant| t.elapsed() > Duration::from_secs(30)) {
            asked = Some(Instant::now());
            let battery = read_battery();
            let mut s = state.lock().unwrap();
            // A sleeping mouse does not answer, so keep its last level for a while.
            if s.wireless_mouse && (battery.is_some() || answered.elapsed() > Duration::from_secs(1800)) {
                s.mouse = battery;
                answered = Instant::now();
            }
        }
        sleep(Duration::from_millis(500));
    }
}

fn system_thread(state: &State) {
    init_com();
    let mut output: Option<(IAudioEndpointVolume, String)> = None;
    let mut last_volume = None;
    let mut last_cpu = cpu_times();
    let mut last_battery = battery();
    let gpu = open_gpu_query();
    let mut in_call = None;
    let _cameras = watch_cameras(state); // without it there is only no camera dot
    let (mut last_network, mut measured) = (network_bytes(), Instant::now());
    for tick in 0u64.. {
        if tick % 10 == 0 {
            let cpu = cpu_times();
            let (idle, total) = (cpu.0 - last_cpu.0, cpu.1 - last_cpu.1);
            last_cpu = cpu;
            let mut memory = MEMORYSTATUSEX {
                dwLength: size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            let _ = unsafe { GlobalMemoryStatusEx(&mut memory) };
            let battery = battery();
            let gpu = gpu.and_then(read_gpu).unwrap_or(0.0);
            let (network, seconds) = (network_bytes(), measured.elapsed().as_secs_f64().max(0.1));
            measured = Instant::now();
            let recorders = call::recorders().unwrap_or_default();
            call::watch(state, &recorders, &mut in_call);

            let mut s = state.lock().unwrap();
            if total > 0 {
                s.cpu = 1.0 - idle as f32 / total as f32;
            }
            s.memory = memory.dwMemoryLoad as f32 / 100.0;
            s.battery = battery;
            s.gpu = gpu;
            // Totals drop when an adapter is unplugged.
            s.download = network.0.saturating_sub(last_network.0) as f64 / seconds;
            s.upload = network.1.saturating_sub(last_network.1) as f64 / seconds;
            last_network = network;
            s.microphone = !recorders.is_empty();
            if let (Some(old), Some(new)) = (last_battery, battery)
                && battery_toast(old, new)
            {
                s.toasts.push(Toast::Battery { percent: new.0, charging: new.1 });
            }
            drop(s);
            last_battery = battery;
        }
        if tick % 20 == 0 {
            let current = default_output();
            let id = current.as_ref().ok().map(|c| &c.1);
            if id != output.as_ref().map(|o| &o.1) {
                output = current.ok().and_then(|(device, id)| {
                    Some((unsafe { device.Activate(CLSCTX_ALL, None) }.ok()?, id))
                });
                last_volume = None; // a new device's level is not a volume change
            }
        }
        let volume = output.as_ref().and_then(|o| read_volume(&o.0).ok());
        if let (Some(old), Some((level, muted))) = (last_volume, volume)
            && old != (level, muted)
        {
            state.lock().unwrap().toasts.push(Toast::Volume { level, muted });
        }
        last_volume = volume;
        sleep(Duration::from_millis(100));
    }
}

// ---------- media ----------

/// When one of two players is paused, Windows at once moves on to the other. The card stays with the one
/// that was pressed or picked while that plays or the card is open, and for this long afterwards.
const STAY: Duration = Duration::from_secs(10);

fn stays(status: PlaybackStatus, last_used: Instant) -> bool {
    status == PlaybackStatus::Playing || status != PlaybackStatus::Closed && last_used.elapsed() < STAY
}

fn status(session: &Session) -> PlaybackStatus {
    session.GetPlaybackInfo().and_then(|p| p.PlaybackStatus()).unwrap_or(PlaybackStatus::Closed)
}

fn player_id(session: &Session) -> String {
    session.SourceAppUserModelId().unwrap_or_default().to_string_lossy()
}

/// Every open player, always in the same order. `icons` also counts how often an icon was looked for:
/// a player that just started may not have opened its sound yet.
fn players(sessions: &[Session], current: Option<&Session>, icons: &mut HashMap<String, (Option<Arc<Image>>, u32)>) -> Vec<Player> {
    let current = current.map(player_id);
    let open = sessions.iter().filter(|s| status(s) != PlaybackStatus::Closed);
    let mut ids: Vec<String> = open.map(player_id).collect();
    ids.sort();
    ids.dedup();
    ids.into_iter()
        .map(|id| {
            let (icon, tries) = icons.entry(id.clone()).or_default();
            if icon.is_none() && *tries < 10 {
                *tries += 1;
                *icon = mixer::app_icon(&id);
            }
            Player { icon: icon.clone(), current: current.as_ref() == Some(&id), id }
        })
        .collect()
}

fn media_thread(state: &State, commands: Receiver<MediaCommand>) {
    init_com();
    let mut manager = None;
    let mut track = (String::new(), String::new());
    let mut changed = Instant::now();
    let mut art = None;
    let mut pressed: Option<(Session, Instant)> = None;
    let mut icons = HashMap::new();
    loop {
        if manager.is_none() {
            manager = SessionManager::RequestAsync().and_then(|m| m.get()).ok();
        }
        if let Some((_, last_used)) = &mut pressed
            && state.lock().unwrap().song_open
        {
            *last_used = Instant::now();
        }
        pressed = pressed.filter(|(session, last_used)| stays(status(session), *last_used));
        let session = match &pressed {
            Some((session, _)) => Some(session.clone()),
            None => manager.as_ref().and_then(|m| m.GetCurrentSession().ok()),
        };
        let media = session.as_ref().and_then(|session| {
            let properties = session.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
            let now = (
                properties.Title().ok()?.to_string_lossy(),
                properties.Artist().unwrap_or_default().to_string_lossy(),
            );
            if now.0.is_empty() {
                return None;
            }
            if now != track {
                track = now;
                changed = Instant::now();
            }
            // Players publish the cover late, so keep looking for a few seconds after a change
            // and hold on to the old cover for the first moments instead of flashing empty.
            if changed.elapsed() < Duration::from_secs(5) {
                match load_art(&properties) {
                    Ok(new) if art.as_deref() != Some(&new) => art = Some(Arc::new(new)),
                    Err(_) if changed.elapsed() > Duration::from_millis(1500) => art = None,
                    _ => {}
                }
            }
            let playing = session.GetPlaybackInfo().ok()?.PlaybackStatus().ok()?
                == PlaybackStatus::Playing;
            let (position, duration) = timeline(session, playing).unwrap_or_default();
            Some(Media {
                title: track.0.clone(),
                artist: track.1.clone(),
                playing,
                position,
                duration,
                art: art.clone(),
            })
        });
        let sessions: Vec<Session> =
            manager.as_ref().and_then(|m| m.GetSessions().ok()).map(|all| all.into_iter().collect()).unwrap_or_default();
        let players = players(&sessions, session.as_ref(), &mut icons);
        let mut s = state.lock().unwrap();
        (s.media, s.players) = (media, players);
        drop(s);

        match commands.recv_timeout(Duration::from_millis(400)) {
            Ok(MediaCommand::Select(id)) => {
                pressed = sessions.into_iter().find(|s| player_id(s) == id).map(|s| (s, Instant::now()));
            }
            Ok(command) => {
                if let Some(session) = &session {
                    if matches!(command, MediaCommand::Toggle) {
                        pressed = Some((session.clone(), Instant::now()));
                    }
                    let _ = match command {
                        MediaCommand::Previous => session.TrySkipPreviousAsync(),
                        MediaCommand::Toggle => session.TryTogglePlayPauseAsync(),
                        MediaCommand::Next => session.TrySkipNextAsync(),
                        MediaCommand::Seek(s) => session.TryChangePlaybackPositionAsync((s * 1e7) as i64),
                        MediaCommand::Select(_) => continue, // handled above
                    }
                    .and_then(|done| done.get());
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn timeline(session: &Session, playing: bool) -> Result<(f64, f64)> {
    let t = session.GetTimelineProperties()?;
    let seconds = |t: TimeSpan| t.Duration as f64 / 1e7;
    let start = seconds(t.StartTime()?);
    let duration = seconds(t.EndTime()?) - start;
    let mut position = seconds(t.Position()?) - start;
    let updated = t.LastUpdatedTime()?.UniversalTime;
    if playing && updated > 0 {
        let now = unsafe { GetSystemTimeAsFileTime() };
        let now = (now.dwHighDateTime as i64) << 32 | now.dwLowDateTime as i64;
        position += (now - updated) as f64 / 1e7;
    }
    Ok((position.clamp(0.0, duration.max(0.0)), duration))
}

fn load_art(
    properties: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Result<Image> {
    let stream = properties.Thumbnail()?.OpenReadAsync()?.get()?;
    unsafe {
        let stream: IStream = CreateStreamOverRandomAccessStream(&stream)?;
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_ALL)?;
        let decoder =
            wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        decode(&wic, &decoder, ART_SIZE, ART_SIZE)
    }
}

pub fn load_picture(path: &str, width: u32, height: u32) -> Result<Image> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_ALL)?;
        let decoder =
            wic.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        decode(&wic, &decoder, width, height)
    }
}

/// Turns the picture upright, then crops and scales it to fill the given size.
fn decode(wic: &IWICImagingFactory, decoder: &IWICBitmapDecoder, width: u32, height: u32) -> Result<Image> {
    unsafe {
        let frame = decoder.GetFrame(0)?;
        let orientation = frame
            .GetMetadataQueryReader()
            .and_then(|m| {
                let mut value = Default::default();
                m.GetMetadataByName(w!("System.Photo.Orientation"), &mut value)?;
                u16::try_from(&value)
            })
            .unwrap_or(1);
        let turn = match orientation {
            3 => WICBitmapTransformRotate180,
            6 => WICBitmapTransformRotate90,
            8 => WICBitmapTransformRotate270,
            _ => WICBitmapTransformRotate0,
        };
        let mut frame: IWICBitmapSource = frame.cast()?;
        if turn != WICBitmapTransformRotate0 {
            // Rotating needs random access, so decode into memory first.
            let pixels = wic.CreateBitmapFromSource(&frame, WICBitmapCacheOnLoad)?;
            let rotator = wic.CreateBitmapFlipRotator()?;
            rotator.Initialize(&pixels, turn)?;
            frame = rotator.cast()?;
        }
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let crop_w = w.min((h as u64 * width as u64 / height as u64) as u32).max(1) as i32;
        let crop_h = h.min((w as u64 * height as u64 / width as u64) as u32).max(1) as i32;
        let clipper = wic.CreateBitmapClipper()?;
        clipper.Initialize(
            &frame,
            &WICRect { X: (w as i32 - crop_w) / 2, Y: (h as i32 - crop_h) / 2, Width: crop_w, Height: crop_h },
        )?;
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&clipper, width, height, WICBitmapInterpolationModeFant)?;
        let converter = wic.CreateFormatConverter()?;
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut pixels = vec![0; (width * height * 4) as usize];
        converter.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
        Ok(Image { width, height, pixels })
    }
}

// ---------- notifications ----------

// The documented APIs do not expose Do Not Disturb; this WNF state (0 = off) is what the shell uses.
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryWnfStateData(
        name: *const u64, type_id: *const u8, scope: *const u8,
        stamp: *mut u32, buffer: *mut u32, size: *mut u32,
    ) -> i32;
}

fn do_not_disturb() -> bool {
    let (name, mut stamp, mut value, mut size) = (0x0D83063EA3BF1C75u64, 0, 0u32, 4);
    let null = std::ptr::null();
    unsafe { NtQueryWnfStateData(&name, null, null, &mut stamp, &mut value, &mut size) == 0 && value != 0 }
}

fn notification_thread(state: &State) {
    init_com();
    let listener = UserNotificationListener::Current().and_then(|l| {
        let access = l.RequestAccessAsync()?.get()?;
        Ok((access == UserNotificationListenerAccessStatus::Allowed).then_some(l))
    });
    let Ok(Some(listener)) = listener else { return };
    let mut seen: Option<HashSet<u32>> = None;
    loop {
        let list = listener.GetNotificationsAsync(NotificationKinds::Toast).and_then(|l| l.get());
        if let Ok(list) = list {
            let current: Vec<_> = list.into_iter().filter_map(|n| Some((n.Id().ok()?, n))).collect();
            if let Some(seen) = &seen {
                let quiet = do_not_disturb();
                let new = current.iter().filter(|(id, _)| !seen.contains(id));
                let toasts: Vec<_> = new.filter_map(|(_, n)| notice(n, quiet).ok()).collect();
                state.lock().unwrap().toasts.extend(toasts);
            }
            seen = Some(current.iter().map(|(id, _)| *id).collect());
        }
        sleep(Duration::from_millis(700));
    }
}

fn notice(n: &UserNotification, quiet: bool) -> Result<Toast> {
    let app = n.AppInfo().and_then(|a| a.DisplayInfo()?.DisplayName()).unwrap_or_default();
    let id = n.AppInfo().and_then(|a| a.AppUserModelId()).unwrap_or_default().to_string_lossy();
    let visual = n.Notification()?.Visual()?;
    let binding = visual.GetBinding(&HSTRING::from("ToastGeneric")).or_else(|_| visual.Bindings()?.GetAt(0))?;
    let mut lines = binding
        .GetTextElements()?
        .into_iter()
        .filter_map(|t| Some(t.Text().ok()?.to_string_lossy().replace(['\r', '\n'], " ")));
    Ok(Toast::Notice {
        app: app.to_string_lossy(),
        title: lines.next().unwrap_or_default(),
        body: lines.collect::<Vec<_>>().join(" "),
        quiet,
        id,
    })
}

// ---------- spectrum ----------

const WINDOW: usize = 1024;
/// Three probe frequencies per visible bar.
const PROBES: [[f32; 3]; BANDS] = [
    [60.0, 90.0, 130.0],
    [200.0, 300.0, 420.0],
    [600.0, 900.0, 1300.0],
    [2000.0, 2900.0, 4000.0],
    [5500.0, 8000.0, 11000.0],
];

/// Hann-windowed amplitude of one frequency (Goertzel).
fn amplitude(samples: &[f32], rate: f32, frequency: f32) -> f32 {
    let w = TAU * frequency / rate;
    let (mut a, mut b) = (0.0, 0.0);
    for (i, sample) in samples.iter().enumerate() {
        let hann = 0.5 - 0.5 * (TAU * i as f32 / samples.len() as f32).cos();
        (a, b) = (sample * hann + 2.0 * w.cos() * a - b, a);
    }
    4.0 * (a * a + b * b - 2.0 * w.cos() * a * b).max(0.0).sqrt() / samples.len() as f32
}

fn levels(samples: &[f32], rate: f32) -> [f32; BANDS] {
    std::array::from_fn(|band| {
        let peak = PROBES[band].iter().map(|&f| amplitude(samples, rate, f)).fold(0.0, f32::max);
        // Music falls off with frequency, so lift the upper bars by 5 dB each.
        ((20.0 * peak.max(1e-6).log10() + 50.0 + 5.0 * band as f32) / 45.0).clamp(0.0, 1.0)
    })
}

fn capture_spectrum(state: &State) -> Result<()> {
    unsafe {
        let (device, id) = default_output()?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let format = client.GetMixFormat()?;
        let (channels, rate, bits) =
            ((*format).nChannels as usize, (*format).nSamplesPerSec as f32, (*format).wBitsPerSample);
        let ready =
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 2_000_000, 0, format, None);
        CoTaskMemFree(Some(format as _));
        ready?;
        if bits != 32 {
            return Ok(()); // the shared-mode mix is 32-bit float on every supported Windows
        }
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let mut samples = vec![0.0f32; WINDOW];
        for tick in 1u32.. {
            sleep(Duration::from_millis(25));
            let mut received = false;
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 && frames > 0 {
                    let raw = std::slice::from_raw_parts(data as *const f32, frames as usize * channels);
                    samples.extend(raw.chunks(channels).map(|f| f.iter().sum::<f32>() / channels as f32));
                    received = true;
                }
                capture.ReleaseBuffer(frames)?;
            }
            samples.drain(..samples.len() - WINDOW);
            state.lock().unwrap().bands = if received { levels(&samples, rate) } else { [0.0; BANDS] };
            if tick % 40 == 0 && (!is_playing(state) || default_output()?.1 != id) {
                break;
            }
        }
        client.Stop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectrum_finds_the_tone() {
        let tone: Vec<f32> = (0..WINDOW).map(|i| 0.5 * (TAU * 900.0 * i as f32 / 48000.0).sin()).collect();
        assert!((amplitude(&tone, 48000.0, 900.0) - 0.5).abs() < 0.05);
        let l = levels(&tone, 48000.0);
        assert!(l[2] > 0.9 && l[0] < 0.3 && l[4] < 0.5, "{l:?}");
        assert_eq!(levels(&[0.0; WINDOW], 48000.0), [0.0; BANDS]);
    }

    #[test]
    #[ignore = "reads this PC's notifications; prints only their shape"]
    fn live_notifications() {
        init_com();
        let listener = UserNotificationListener::Current().unwrap();
        println!("access {:?}, do not disturb {}", listener.GetAccessStatus().unwrap(), do_not_disturb());
        let asked = listener.RequestAccessAsync().and_then(|a| a.get());
        println!("asked for access: {asked:?}");
        let state = State::default();
        let s = state.clone();
        spawn(move || notification_thread(&s));
        sleep(Duration::from_secs(6)); // send a notification meanwhile to see it arrive
        println!("arrived: {}", state.lock().unwrap().toasts.len());
        for n in listener.GetNotificationsAsync(NotificationKinds::Toast).unwrap().get().unwrap() {
            let id = n.AppInfo().and_then(|a| a.AppUserModelId()).unwrap_or_default();
            let lengths = |n: &UserNotification| -> Result<Vec<usize>> {
                let binding = n.Notification()?.Visual()?.GetBinding(&HSTRING::from("ToastGeneric"))?;
                Ok(binding.GetTextElements()?.into_iter().filter_map(|t| Some(t.Text().ok()?.len())).collect())
            };
            println!("{id}: text lengths {:?}", lengths(&n));
        }
    }

    #[test]
    #[ignore = "opens the default microphone for a second; no sound is read"]
    fn live_microphone() {
        init_com();
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let microphone = devices.GetDefaultAudioEndpoint(eCapture, eMultimedia).unwrap();
            let client: IAudioClient = microphone.Activate(CLSCTX_ALL, None).unwrap();
            let format = client.GetMixFormat().unwrap();
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, format, None).unwrap();
            let before = !call::recorders().unwrap().is_empty();
            client.Start().unwrap();
            sleep(Duration::from_millis(500));
            let started = Instant::now();
            let during = !call::recorders().unwrap().is_empty();
            println!("microphone in use before {before}, during {during}, check took {:?}", started.elapsed());
            client.Stop().unwrap();
            drop(client);
            sleep(Duration::from_millis(500));
            println!("after {}", !call::recorders().unwrap().is_empty());
            assert!(during);
        }
    }

    #[test]
    fn the_card_stays_with_the_chosen_player() {
        let (now, before) = (Instant::now(), Instant::now().checked_sub(STAY).unwrap());
        assert!(stays(PlaybackStatus::Playing, before));
        assert!(stays(PlaybackStatus::Paused, now) && !stays(PlaybackStatus::Paused, before));
        assert!(!stays(PlaybackStatus::Closed, now));
    }

    #[test]
    #[ignore = "lists the players open on this PC; changes nothing"]
    fn live_players() {
        init_com();
        let manager = SessionManager::RequestAsync().unwrap().get().unwrap();
        let sessions: Vec<Session> = manager.GetSessions().unwrap().into_iter().collect();
        let current = manager.GetCurrentSession().ok();
        for p in players(&sessions, current.as_ref(), &mut HashMap::new()) {
            println!("player {} icon {} current {}", p.id, p.icon.is_some(), p.current);
            assert!(p.icon.is_some());
        }
    }

    #[test]
    #[ignore = "needs the camera service"]
    fn live_camera_monitor() {
        init_com();
        let state = State::default();
        let _monitor = watch_cameras(&state).unwrap();
        sleep(Duration::from_secs(1));
        println!("camera in use: {}", state.lock().unwrap().camera);
    }

    #[test]
    fn gpu_load_is_the_busiest_engine() {
        let load = busiest_engine([
            ("pid_1_luid_0x0_phys_0_eng_0_engtype_3D".to_string(), 30.0),
            ("pid_2_luid_0x0_phys_0_eng_0_engtype_3D".to_string(), 15.0),
            ("pid_1_luid_0x0_phys_0_eng_1_engtype_Copy".to_string(), 40.0),
        ].into_iter());
        assert_eq!(load, 0.45);
        assert_eq!(busiest_engine(std::iter::empty()), 0.0);
    }

    #[test]
    fn battery_toasts_only_on_real_changes() {
        assert!(battery_toast((50, false), (50, true)));
        assert!(battery_toast((21, false), (20, false)));
        assert!(battery_toast((11, false), (9, false)));
        assert!(!battery_toast((20, false), (19, false)));
        assert!(!battery_toast((21, true), (20, true)));
    }
}
