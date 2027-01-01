//! Weather and city search from open-meteo.com, which needs no account or key.
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use windows::Data::Json::JsonObject;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Networking::WinHttp::{IWinHttpRequest, WinHttpRequest};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{BSTR, HSTRING, Result, VARIANT, h};

use crate::sources::State;

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub name: String,
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Day {
    /// Year, month, day
    pub date: [u16; 3],
    pub code: u32,
    pub high: f64,
    pub low: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Weather {
    pub temperature: f64,
    pub feels: f64,
    pub wind: f64,
    pub code: u32,
    pub daytime: bool,
    pub days: Vec<Day>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub query: String,
    /// None when the service could not be reached.
    pub places: Option<Vec<Place>>,
}

pub enum WeatherCommand {
    Search(String),
    Show(Place),
}

pub fn run(state: &State, commands: Receiver<WeatherCommand>, mut place: Option<Place>) {
    let mut wait = Duration::ZERO;
    loop {
        match commands.recv_timeout(wait) {
            Ok(WeatherCommand::Search(query)) => {
                let places = search(&query).ok();
                state.lock().unwrap().found = Some(Found { query, places });
                continue;
            }
            Ok(WeatherCommand::Show(new)) => {
                place = Some(new);
                state.lock().unwrap().weather = None;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let Some(place) = &place else {
            wait = Duration::from_secs(3600);
            continue;
        };
        let weather = forecast(place);
        wait = Duration::from_secs(if weather.is_ok() { 900 } else { 60 });
        let mut s = state.lock().unwrap();
        s.weather_failed = weather.is_err();
        if let Ok(weather) = weather {
            s.weather = Some(weather); // an old reading beats none while offline
        }
    }
}

fn get(url: &str) -> Result<JsonObject> {
    // WinHTTP, because Windows.Web.Http fails with 0x80072F8F on api.open-meteo.com's valid certificate.
    let body = unsafe {
        let request: IWinHttpRequest = CoCreateInstance(&WinHttpRequest, None, CLSCTX_ALL)?;
        request.SetTimeouts(10_000, 10_000, 10_000, 10_000)?;
        request.Open(&BSTR::from("GET"), &BSTR::from(url), &VARIANT::from(false))?;
        request.Send(&VARIANT::default())?;
        if request.Status()? != 200 {
            return Err(E_FAIL.into());
        }
        request.ResponseText()?
    };
    JsonObject::Parse(&HSTRING::from_wide(body.as_wide())?)
}

fn forecast(place: &Place) -> Result<Weather> {
    parse_forecast(&get(&format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.2}&longitude={:.2}&timezone=auto&forecast_days=5\
         &current=temperature_2m,apparent_temperature,weather_code,is_day,wind_speed_10m\
         &daily=weather_code,temperature_2m_max,temperature_2m_min",
        place.latitude, place.longitude
    ))?)
}

fn parse_forecast(json: &JsonObject) -> Result<Weather> {
    let now = json.GetNamedObject(h!("current"))?;
    let daily = json.GetNamedObject(h!("daily"))?;
    let (dates, codes) = (daily.GetNamedArray(h!("time"))?, daily.GetNamedArray(h!("weather_code"))?);
    let highs = daily.GetNamedArray(h!("temperature_2m_max"))?;
    let lows = daily.GetNamedArray(h!("temperature_2m_min"))?;
    let days = (0..dates.Size()?)
        .map(|i| {
            let text = dates.GetStringAt(i)?.to_string_lossy();
            let mut parts = text.split('-').map(|p| p.parse().unwrap_or(1));
            Ok(Day {
                date: std::array::from_fn(|_| parts.next().unwrap_or(1)),
                code: codes.GetNumberAt(i)? as u32,
                high: highs.GetNumberAt(i)?,
                low: lows.GetNumberAt(i)?,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Weather {
        temperature: now.GetNamedNumber(h!("temperature_2m"))?,
        feels: now.GetNamedNumber(h!("apparent_temperature"))?,
        wind: now.GetNamedNumber(h!("wind_speed_10m"))?,
        code: now.GetNamedNumber(h!("weather_code"))? as u32,
        daytime: now.GetNamedNumber(h!("is_day"))? != 0.0,
        days,
    })
}

/// Accepts "city" or "city, country".
fn search(query: &str) -> Result<Vec<Place>> {
    let (city, country) = query.split_once(',').unwrap_or((query, ""));
    let city: String = city.trim().bytes().map(|b| format!("%{b:02X}")).collect();
    let url = format!("https://geocoding-api.open-meteo.com/v1/search?name={city}&count=50&language=en&format=json");
    parse_places(&get(&url)?, country)
}

fn parse_places(json: &JsonObject, country: &str) -> Result<Vec<Place>> {
    let Ok(results) = json.GetNamedArray(h!("results")) else { return Ok(Vec::new()) }; // no match
    let country = country.trim().to_lowercase();
    let mut places = Vec::new();
    for i in 0..results.Size()? {
        let r = results.GetObjectAt(i)?;
        let mut parts: Vec<String> = [h!("name"), h!("admin1"), h!("country")]
            .iter()
            .filter_map(|key| Some(r.GetNamedString(key).ok()?.to_string_lossy()))
            .collect();
        parts.dedup();
        if parts[1.min(parts.len())..].iter().any(|p| p.to_lowercase().contains(&country)) || country.is_empty() {
            places.push(Place {
                name: parts.join(", "),
                latitude: r.GetNamedNumber(h!("latitude"))?,
                longitude: r.GetNamedNumber(h!("longitude"))?,
            });
        }
    }
    places.truncate(4);
    Ok(places)
}

/// Emoji and words for a WMO weather code.
pub fn describe(code: u32, daytime: bool) -> (&'static str, &'static str) {
    match code {
        0 if daytime => ("☀️", "Clear"),
        0 => ("🌙", "Clear"),
        1 | 2 if daytime => ("⛅", "Partly cloudy"),
        1..=3 => ("☁️", "Cloudy"),
        45 | 48 => ("🌫️", "Fog"),
        51..=57 => ("🌦️", "Drizzle"),
        61..=67 | 80..=82 => ("🌧️", "Rain"),
        71..=77 | 85 | 86 => ("🌨️", "Snow"),
        95.. => ("⛈️", "Thunderstorm"),
        _ => ("☁️", "Cloudy"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    #[test]
    #[ignore = "asks the real service"]
    fn live_forecast() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
        let place = search("Athens, Greece").unwrap().remove(0);
        let weather = forecast(&place).unwrap();
        println!("{} {weather:?}", place.name);
        assert_eq!(weather.days.len(), 5);
    }

    #[test]
    fn forecast_and_places_parse() {
        let json = JsonObject::Parse(h!(r#"{"current":{"temperature_2m":12.4,"apparent_temperature":10,"weather_code":61,
            "is_day":0,"wind_speed_10m":9.6},"daily":{"time":["2027-01-01"],"weather_code":[3],
            "temperature_2m_max":[14.1],"temperature_2m_min":[6]}}"#)).unwrap();
        let w = parse_forecast(&json).unwrap();
        assert_eq!((w.temperature, w.code, w.daytime), (12.4, 61, false));
        assert_eq!(w.days, [Day { date: [2027, 1, 1], code: 3, high: 14.1, low: 6.0 }]);

        let json = JsonObject::Parse(h!(r#"{"results":[
            {"name":"Athens","admin1":"Georgia","country":"United States","latitude":33.9,"longitude":-83.3},
            {"name":"Athens","admin1":"Attica","country":"Greece","latitude":37.9,"longitude":23.7}]}"#)).unwrap();
        assert_eq!(parse_places(&json, "").unwrap().len(), 2);
        let greek = parse_places(&json, " greece").unwrap();
        assert_eq!(greek.len(), 1);
        assert_eq!(greek[0].name, "Athens, Attica, Greece");
        assert!(parse_places(&JsonObject::new().unwrap(), "").unwrap().is_empty());
    }
}
