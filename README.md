# <img src="https://raw.githubusercontent.com/giannisBFMV/windyisle/main/assets/icon.png" width="36" alt=""> Windyisle

**A dynamic island for Windows.** Your music, calls, volume, timers, weather and notifications in one small pill at the top of the screen.

**Free and open source** ([MIT](LICENSE)). No account, no ads, no tracking, and everything except the weather stays on your PC.

<p align="center">
  <img src="https://raw.githubusercontent.com/giannisBFMV/windyisle/main/assets/demo.webp" alt="Windyisle opening from a pill and moving through its song, call, clock, timer, calendar, weather, mixer and system cards" width="640">
</p>

- 🎵 **Music.** Cover, controls and a progress bar you can drag, in the colors of the album. Several players open? Pick the one to control.
- 🎙️ **Calls.** In a call in Discord, WhatsApp, Teams and similar apps, you get a card to mute your microphone, see that it picks you up and set the call's volume.
- 🎚️ **Volume mixer.** A slider for every app that plays sound, and a switch between speakers and headphones.
- ⏱️ **Timer and stopwatch.** The time left stays visible in the pill.
- 🔔 **Notifications.** From Windows and from your phone through Phone Link. Click one to open it.
- 🌤️ **Clock, calendar, weather and system.** CPU, GPU, memory and network included.
- 🟠 **Privacy dots.** Orange while an app uses your microphone, green for the camera.
- 🎨 **Yours.** A solid color, a gradient or your wallpaper's colors. Arrange or hide cards, and drag the island anywhere, on any monitor.

<p align="center">
  <img src="https://raw.githubusercontent.com/giannisBFMV/windyisle/main/assets/cards.png" alt="The song, call, mixer, timer, weather, calendar, system and notification cards" width="760">
</p>

## Download

**Option 1: the exe.** Get **`windyisle.exe`** from the [latest release](https://github.com/giannisBFMV/windyisle/releases/latest) and double-click it. It's a single file under 1 MB, with nothing to install.

**Option 2: npm.** With [Node.js](https://nodejs.org) installed:

```bash
npx windyisle
```

> Windows SmartScreen may warn you because the app isn't code-signed.
> Click **More info → Run anyway**, or [build it yourself](#build-from-source).

Made for 64-bit Windows 11. Windows 10 hasn't been tested.

## Usage

| Do this | To |
|---|---|
| **Hover** over the island | open it |
| **Scroll**, or click the dots | change card |
| **Drag** it | move it (it remembers where) |
| **Right-click** it | change theme, clock background, monitor, cards, weather location and notifications, pin it on top, start it with Windows, or quit |

Turn on **Wireless mouse** in the same menu to see your mouse's battery in the pill. It supports the same mice as [TrayMouse](https://github.com/giannisBFMV/traymouse#supported-mice).

If you run it with `npx`, **Start with Windows** starts a copy kept in `%LOCALAPPDATA%\Windyisle`, so clearing npm's cache doesn't break it. To update that copy, quit Windyisle and run `npx windyisle@latest`.

To remove Windyisle, untick **Start with Windows**, quit it and delete the exe. If you used `npx`, delete the `%LOCALAPPDATA%\Windyisle` folder too.

## Privacy: what's local and what's online

Windyisle is **open source**: all of its code is in [this repository](https://github.com/giannisBFMV/windyisle), so you can check everything below or build the app yourself. It collects no data: no accounts, analytics, telemetry or update checks.

| What | Where |
|---|---|
| Music, album covers and player controls | 💻 **Local.** Read from Windows, which gets them from your player |
| The moving music bars | 💻 **Local.** Worked out live from the sound your PC is playing; that sound is never saved or sent |
| Notifications, including your phone's | 💻 **Local.** Read from Windows; never saved or sent |
| Calls and microphone | 💻 **Local.** It reads how loud the microphone is while you're in a call. It never records or listens to what you say |
| App volumes and sound output | 💻 **Local** |
| CPU, GPU, memory, network speed and mouse battery | 💻 **Local** |
| Clock, calendar, timer and stopwatch | 💻 **Local** |
| Your settings | 💻 **Local.** Kept in the registry under `HKCU\Software\Windyisle` |
| **Weather** | 🌐 **Online**, and only if you set a location. The city name you search for and the location's approximate coordinates (about 1 km) go to [Open-Meteo](https://open-meteo.com), which also sees your IP address, as any website does |

No weather location set? Then Windyisle never goes online by itself. The `npx` command does use the internet, to download the app from npm.

## Good to know

- Windows has no official way for apps to change the default sound output, so that switch uses an undocumented one that a Windows update could break.
- Muting a call mutes the microphone in Windows, so the app you're calling with won't show its own mute icon.

## Build from source

With [Rust](https://rustup.rs) installed:

```bash
cargo build --release
```

If the linker fails because the project sits in a very long folder path, add `--target-dir "$env:TEMP\windyisle"`.

`windows` stays at 0.58 and the toolchain at `gnu`, because newer versions need Visual Studio's C++ tools or a full MinGW to link.

`cargo test` runs the tests. `cargo test render -- --ignored` draws every view to `cards.bmp` in the temp folder.

| File | What it does |
|---|---|
| `src/main.rs` | window, input, state and animation |
| `src/cards.rs` | the layout of every view |
| `src/menu.rs`, `src/picker.rs` | the right-click menu and the color picker |
| `src/theme.rs`, `src/wallpaper.rs` | backgrounds, readable text colors, the desktop's colors |
| `src/sources.rs` | media, battery, notifications, privacy dots and sound spectrum |
| `src/mixer.rs`, `src/call.rs` | app volumes and outputs; calls and the microphone |
| `src/timer.rs`, `src/weather.rs`, `src/settings.rs` | timer, weather and saved choices |
| `src/mice.rs` | mouse battery, shared with TrayMouse |
| `src/draw.rs` | Direct2D drawing |

## Credits

Inspired by the [Dynamic Island mod for Windhawk](https://windhawk.net/mods/dynamic-island-for-windows). Weather data by [Open-Meteo.com](https://open-meteo.com) (CC BY 4.0).

## License

[MIT](LICENSE)
