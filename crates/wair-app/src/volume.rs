use crate::{
    AppHandle, State,
    backend::Core,
    i18n::{t, tf},
    osd, ui,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock, mpsc},
    time::{Duration, Instant},
};
use wair_core::settings::{SettingsStore, days_from_civil, write_atomic};
use wair_win::heart_window::local_stamp;

pub const LIMITS: [i32; 5] = [-30, -24, -18, -12, -6];

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct Hour {
    pub seconds: u32,
    pub high: u32,
    pub peak: Option<f32>,
    sum: f64,
}

impl Hour {
    pub fn average(&self) -> f64 {
        self.sum / f64::from(self.seconds.max(1))
    }

    fn add(&mut self, db: f32, limit: i32) {
        self.seconds += 1;
        self.high += u32::from(db >= limit as f32);
        self.sum += f64::from(db);
        self.peak = Some(self.peak.unwrap_or(db).max(db));
    }

    pub fn day(hours: &[Self; 24]) -> Self {
        hours.iter().fold(Self::default(), |mut sum, h| {
            sum.seconds += h.seconds;
            sum.high += h.high;
            sum.sum += h.sum;
            if let Some(v) = h.peak {
                sum.peak = Some(sum.peak.unwrap_or(v).max(v));
            }
            sum
        })
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Exposure {
    pub db: f32,
    pub time: u32,
    pub duration: u32,
}

type Exposures = BTreeMap<u32, Exposure>;

#[derive(Clone, Serialize, Deserialize)]
pub struct View {
    pub alerts: bool,
    pub record: bool,
    pub limit: i32,
    pub days: BTreeMap<u32, [Hour; 24]>,
    pub exposure: Exposures,
    #[serde(skip)]
    pub current: Option<f32>,
    #[serde(skip)]
    pub save_error: bool,
    #[serde(skip)]
    pub import_status: &'static str,
}

impl Default for View {
    fn default() -> Self {
        Self {
            alerts: true,
            record: true,
            limit: -12,
            days: BTreeMap::new(),
            exposure: BTreeMap::new(),
            current: None,
            save_error: false,
            import_status: "",
        }
    }
}

fn ordinal(date: u32) -> i64 {
    days_from_civil((date / 10000).into(), (date / 100 % 100).into(), (date % 100).into())
}

fn recent(today: u32, date: u32) -> bool {
    (0..7).contains(&(ordinal(today) - ordinal(date)))
}

impl View {
    fn prune(&mut self, today: u32) -> bool {
        let before = self.days.len() + self.exposure.len();
        self.days.retain(|&date, hours| {
            recent(today, date)
                && hours.iter().all(|h| {
                    h.seconds <= 86400
                        && h.high <= h.seconds
                        && h.sum.is_finite()
                        && h.peak.is_none_or(|v| (-120.0..=30.).contains(&v))
                })
        });
        self.exposure.retain(|&date, _| recent(today, date));
        before != self.days.len() + self.exposure.len()
    }

    fn sample(&mut self, date: u32, second: u32, value: Option<f32>) {
        self.current = value;
        if self.record
            && let Some(db) = value
        {
            self.days.entry(date).or_default()[(second / 3600).min(23) as usize].add(db, self.limit);
        }
    }
}

// Apple Health export dates include a numeric UTC offset. Retain the source's local calendar date.
fn stamp(s: &str) -> Option<(u32, u32, i64)> {
    let number = |a, b| s.get(a..b)?.parse::<u32>().ok();
    let (y, m, d, h, min, sec) =
        (number(0, 4)?, number(5, 7)?, number(8, 10)?, number(11, 13)?, number(14, 16)?, number(17, 19)?);
    let sign = match s.get(20..21)? {
        "+" => 1,
        "-" => -1,
        _ => return None,
    };
    let offset = sign * i64::from(number(21, 23)? * 3600 + number(23, 25)? * 60);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || h >= 24 || min >= 60 || sec >= 60 {
        return None;
    }
    let date = y * 10000 + m * 100 + d;
    let time = h * 3600 + min * 60 + sec;
    Some((date, time, ordinal(date) * 86400 + i64::from(time) - offset))
}

fn exposure_record(row: &quick_xml::events::BytesStart<'_>) -> Option<(u32, Exposure)> {
    let field = |key: &[u8]| {
        let attr = row.try_get_attribute(key).ok()??;
        String::from_utf8(attr.value.into_owned()).ok()
    };
    if field(b"type")? != "HKQuantityTypeIdentifierHeadphoneAudioExposure" || field(b"unit")? != "dBASPL" {
        return None;
    }
    let db = field(b"value")?.parse::<f32>().ok()?;
    let (date, time, start) = stamp(&field(b"startDate")?)?;
    let end = stamp(&field(b"endDate")?)?.2;
    let duration = u32::try_from(end - start).ok()?;
    if !db.is_finite() || duration == 0 {
        return None;
    }
    Some((date, Exposure { db, time, duration }))
}

// Stream the export. Never retain other health fields or combine Apple LAeq with PC peaks.
fn import_xml(input: impl std::io::BufRead, today: u32) -> Result<Exposures, ()> {
    use quick_xml::{Reader, events::Event};
    let mut reader = Reader::from_reader(input);
    let mut buf = Vec::new();
    let mut out = Exposures::new();
    loop {
        match reader.read_event_into(&mut buf).map_err(|_| ())? {
            Event::Start(row) | Event::Empty(row) if row.name().as_ref() == b"Record" => {
                if let Some((date, value)) = exposure_record(&row)
                    && recent(today, date)
                    && out.get(&date).is_none_or(|old| value.db > old.db)
                {
                    out.insert(date, value);
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

#[derive(Default)]
struct Alert {
    since: Option<Instant>,
    last: Option<Instant>,
    notified: Option<Instant>,
}

impl Alert {
    fn tick(&mut self, now: Instant, high: bool) -> bool {
        if self.last.is_some_and(|prev| now.duration_since(prev) > Duration::from_secs(2)) {
            self.since = None;
        }
        self.last = Some(now);
        if !high {
            self.since = None;
            return false;
        }
        if now.duration_since(*self.since.get_or_insert(now)) < Duration::from_secs(5)
            || self.notified.is_some_and(|at| now.duration_since(at) < Duration::from_secs(600))
        {
            return false;
        }
        self.notified = Some(now);
        true
    }
}

pub fn warning(db: f32) -> osd::Item {
    osd::Item::new(&ui::WARN16, tf("volume.warning", &[("value", &format!("{db:.1}"))]), t("volume.reduce"), osd::Tone::Fail)
}

pub enum Change {
    Pair(Option<u64>),
    Alerts(bool),
    Record(bool),
    Limit(i32),
    Clear,
    Import,
    Imported(u64, Result<Option<Exposures>, ()>),
}
static TX: OnceLock<mpsc::Sender<Change>> = OnceLock::new();

pub fn change(c: Change) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(c);
    }
}

pub fn start(core: &Arc<Core>, main: AppHandle<State>) {
    let (tx, rx) = mpsc::channel();
    if TX.set(tx).is_err() {
        return;
    }
    let previous = std::sync::Mutex::new(None);
    core.subscribe(move |snap| {
        let mut last = previous.lock().unwrap_or_else(|e| e.into_inner());
        if *last != snap.attached {
            *last = snap.attached;
            change(Change::Pair(*last));
        }
    });
    if let Err(e) = std::thread::Builder::new().name("volume-monitor".into()).spawn(move || run(rx, main)) {
        log::warn!("volume monitor: {e}");
    }
}

fn run(rx: mpsc::Receiver<Change>, main: AppHandle<State>) {
    let Some(dir) = SettingsStore::default_dir() else { return };
    let file = dir.join("Super-AirPods").join("volume.json");
    let mut view: View = std::fs::read(&file).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default();
    if !LIMITS.contains(&view.limit) {
        view.limit = -12;
    }
    let mut today = local_stamp().0;
    let mut dirty = view.prune(today);
    let initial = view.clone();
    main.update(move |s, _| s.volume = initial);
    let mut pair = None;
    let mut alert = Alert::default();
    let mut next = Instant::now();
    let mut saved = next;
    let mut meters = Vec::new();
    let mut peak: Option<f32> = None;
    let mut generation = 0;
    loop {
        let now = Instant::now();
        let flush;
        if now >= next {
            let (date, sec) = local_stamp();
            let rollover = date != today;
            if rollover {
                today = date;
                dirty |= view.prune(today);
            }
            let value = if now.duration_since(next) < Duration::from_secs(1) {
                peak.take()
            } else {
                peak = None;
                None
            };
            next = now + Duration::from_secs(1);
            meters = pair.filter(|_| view.alerts || view.record).map(wair_win::audio::output_meters).unwrap_or_default();
            if alert.tick(now, view.alerts && value.is_some_and(|db| db >= view.limit as f32)) {
                osd::show(vec![warning(value.unwrap())]);
            }
            flush = value.is_none() && view.current.is_some();
            if !rollover && value.is_none() && !flush && !dirty {
                continue;
            }
            dirty |= view.record && value.is_some();
            view.sample(date, sec, value);
        } else {
            let wait = if meters.is_empty() { next - now } else { (next - now).min(Duration::from_millis(100)) };
            match rx.recv_timeout(wait) {
                Ok(Change::Pair(address)) => {
                    if pair == address {
                        continue;
                    }
                    pair = address;
                    alert = Alert::default();
                    view.current = None;
                    peak = None;
                    meters.clear();
                }
                Ok(Change::Alerts(on)) => {
                    view.alerts = on;
                    alert = Alert::default();
                    dirty = true;
                }
                Ok(Change::Limit(v)) => {
                    view.limit = v;
                    alert = Alert::default();
                    dirty = true;
                }
                Ok(Change::Record(on)) => {
                    view.record = on;
                    dirty = true;
                }
                Ok(Change::Clear) => {
                    peak = None;
                    view.days.clear();
                    view.exposure.clear();
                    view.import_status = "";
                    generation += 1;
                    dirty = true;
                }
                Ok(Change::Import) => {
                    if view.import_status == "volume.loading" {
                        continue;
                    }
                    generation += 1;
                    let id = generation;
                    view.import_status = "volume.loading";
                    std::thread::spawn(move || {
                        let result =
                            wair_win::heart_files::pick_health_xml(&t("volume.import")).map_err(|_| ()).and_then(|path| {
                                let Some(path) = path else { return Ok(None) };
                                let file = std::fs::File::open(path).map_err(|_| ())?;
                                import_xml(std::io::BufReader::new(file), local_stamp().0).map(Some)
                            });
                        change(Change::Imported(id, result));
                    });
                }
                Ok(Change::Imported(id, result)) => {
                    if id != generation {
                        continue;
                    }
                    view.import_status = match result {
                        Err(()) => "volume.invalid",
                        Ok(None) => "",
                        Ok(Some(data)) if data.is_empty() => "volume.empty",
                        Ok(Some(data)) => {
                            view.exposure.extend(data);
                            dirty = true;
                            "volume.loaded"
                        }
                    };
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    for v in meters.iter().filter_map(|m| m.peak_dbfs()) {
                        peak = Some(peak.unwrap_or(v).max(v));
                    }
                    continue;
                }
                Err(_) => return,
            }
            flush = true;
        }
        if dirty && (flush || saved.elapsed() >= Duration::from_secs(15)) {
            saved = Instant::now();
            view.save_error = write_atomic(&file, &serde_json::to_vec(&view).unwrap()).is_err();
            dirty = view.save_error;
        }
        let snapshot = view.clone();
        main.update(move |s, _| s.volume = snapshot);
    }
}

pub fn demo() -> View {
    let mut view = View::default();
    let today = local_stamp().0;
    for (h, v) in [-42., -33., -25., -18., -24., -11., -9., -16., -22., -17., -28.].into_iter().enumerate() {
        for _ in 0..180 {
            view.sample(today, (h as u32 + 7) * 3600, Some(v));
        }
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alerts_require_continuity_and_cool_down() {
        let mut a = Alert::default();
        let start = Instant::now();
        let mut tick = |sec, high| a.tick(start + Duration::from_secs(sec), high);
        for second in 0..5 {
            assert!(!tick(second, true));
        }
        assert!(!tick(5, false));
        for second in 6..11 {
            assert!(!tick(second, true));
        }
        assert!(tick(11, true));
        for second in 12..611 {
            assert!(!tick(second, true));
        }
        assert!(tick(611, true));
        assert!(!tick(1500, true));
    }

    #[test]
    fn history_counts_only_playback_and_survives_restart() {
        let mut view = View::default();
        let date = 20270101;
        view.sample(date, 0, None);
        assert!(view.days.is_empty());
        view.sample(date, 0, Some(-12.));
        view.sample(date, 3600, Some(-30.));
        view.record = false;
        view.sample(date, 3601, Some(-1.));
        let restored: View = serde_json::from_slice(&serde_json::to_vec(&view).unwrap()).unwrap();
        let day = Hour::day(&restored.days[&date]);
        assert_eq!((day.seconds, day.high, day.peak, day.average()), (2, 1, Some(-12.), -21.));
        assert!(!restored.record && restored.current.is_none());
    }

    #[test]
    fn last_seven_dates_include_year_boundaries_and_leap_days() {
        assert!(recent(20270101, 20261226));
        assert!(!recent(20270101, 20261225));
        assert!(!recent(20270101, 20270102));
        assert!(recent(20240306, 20240229));
        assert!(!recent(20240306, 20240228));
    }

    #[test]
    fn health_import_only_uses_headphone_la_eq_and_preserves_duration() {
        let item = |kind: &str, unit: &str, value: &str| {
            format!(
                r#"<Record type="HKQuantityTypeIdentifier{kind}" unit="{unit}" value="{value}" startDate="2026-12-31 23:59:30 +0800" endDate="2027-01-01 00:00:30 +0800"/>"#
            )
        };
        let xml = format!(
            "<HealthData>{}{}{}{}</HealthData>",
            item("HeadphoneAudioExposure", "dBASPL", "71.25"),
            item("HeadphoneAudioExposure", "dBASPL", "62.0"),
            item("HeadphoneAudioExposure", "dBFS", "99"),
            item("EnvironmentalAudioExposure", "dBASPL", "105")
        );
        let data = import_xml(xml.as_bytes(), 20270101).unwrap();
        assert_eq!(data.len(), 1);
        let x = data[&20261231];
        assert_eq!((x.db, x.time, x.duration), (71.25, 86370, 60));
        assert!(import_xml(xml.as_bytes(), 20270110).unwrap().is_empty());
        assert!(import_xml(b"<HealthData></bad>".as_slice(), 20270101).is_err());
    }
}
