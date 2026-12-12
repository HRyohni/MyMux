//! Scheduled prompts: the saved list, when each runs ("radnim danom u 17:00", "every 30 minutes",
//! or a five-field cron line) and the next run after a given moment. Times are local wall clock.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One scheduled prompt as saved (`mymux.schedules`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Schedule {
    pub id: String,
    pub name: String,
    /// When it runs, in the forms `parse` accepts.
    pub when: String,
    pub cwd: String,
    pub prompt: String,
    /// Title of an existing conversation to send the prompt to; empty starts a new conversation.
    pub target: String,
    /// Empty: the default model.
    pub model: String,
    pub mode: String,
    pub enabled: bool,
    /// A run missed while the app was closed runs once at the next start (otherwise it is only reported).
    pub catch_up: bool,
    /// Unix ms; the anchor of "every N minutes" before the first run.
    pub created_at: i64,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            when: "radnim danom u 17:00".into(),
            cwd: String::new(),
            prompt: String::new(),
            target: String::new(),
            model: String::new(),
            mode: "default".into(),
            enabled: true,
            catch_up: false,
            created_at: 0,
        }
    }
}

/// What the scheduler remembers between starts (`mymux.schedulesState`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScheduleState {
    /// Schedule id -> unix ms of its last run.
    pub last_run: BTreeMap<String, i64>,
    /// Schedule id -> the outcome of the last run ("" when it went fine).
    pub last_error: BTreeMap<String, String>,
    /// Schedule id -> (first missed run, how many) while the app was closed.
    pub missed: BTreeMap<String, (i64, u32)>,
    /// The last time the scheduler looked (unix ms); runs after it and before a start were missed.
    pub last_seen: i64,
}

/// A parsed schedule.
#[derive(Debug, Clone, PartialEq)]
pub enum Spec {
    /// Every N minutes from an anchor (the last run).
    Every(u32),
    Cron(Cron),
}

/// Bit sets of the allowed minutes, hours, days of month (1..=31), months (1..=12) and weekdays (0 = Sunday).
#[derive(Debug, Clone, PartialEq)]
pub struct Cron {
    minutes: u64,
    hours: u32,
    days: u32,
    months: u16,
    weekdays: u8,
    /// Both day fields restricted: a day matches either (classic cron).
    days_or: bool,
    /// Exact minutes of the day ("u 8:15, 17:40"); when set, replaces the minute and hour sets.
    times: Vec<u32>,
}

const WEEKDAYS: &[(&[&str], u8)] = &[
    (&["sun", "sunday", "ned", "nedjelja", "nedjeljom"], 0),
    (&["mon", "monday", "pon", "ponedjeljak", "ponedjeljkom"], 1),
    (&["tue", "tuesday", "uto", "utorak", "utorkom"], 2),
    (&["wed", "wednesday", "sri", "srijeda", "srijedom"], 3),
    (&["thu", "thursday", "čet", "cet", "četvrtak", "cetvrtak", "četvrtkom", "cetvrtkom"], 4),
    (&["fri", "friday", "pet", "petak", "petkom"], 5),
    (&["sat", "saturday", "sub", "subota", "subotom"], 6),
];

fn weekday_of(word: &str) -> Option<u8> {
    WEEKDAYS.iter().find(|(names, _)| names.contains(&word)).map(|(_, d)| *d)
}

/// A cron field: `*`, `*/n`, `a`, `a-b`, `a-b/n`, comma lists; `names` maps words (weekdays) to numbers.
fn field(s: &str, lo: u32, hi: u32, names: bool) -> Result<u64, String> {
    let num = |t: &str| -> Result<u32, String> {
        if names {
            if let Some(d) = weekday_of(t) {
                return Ok(d as u32);
            }
        }
        t.parse::<u32>().map_err(|_| format!("'{t}'"))
    };
    let mut bits = 0u64;
    for part in s.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, st)) => (r, st.parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(|| format!("'{part}'"))?),
            None => (part, 1),
        };
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            (num(a)?, num(b)?)
        } else {
            let a = num(range)?;
            (a, if step > 1 { hi } else { a })
        };
        if a < lo || b > hi || a > b {
            return Err(format!("'{part}'"));
        }
        let mut v = a;
        while v <= b {
            bits |= 1 << v;
            v += step;
        }
    }
    Ok(bits)
}

fn parse_cron(s: &str) -> Result<Cron, String> {
    let f: Vec<&str> = s.split_whitespace().collect();
    if f.len() != 5 {
        return Err("cron".into());
    }
    Ok(Cron {
        minutes: field(f[0], 0, 59, false)?,
        hours: field(f[1], 0, 23, false)? as u32,
        days: field(f[2], 1, 31, false)? as u32,
        months: field(f[3], 1, 12, false)? as u16,
        // 7 is Sunday too.
        weekdays: field(f[4], 0, 7, true).map(|b| (b | (b >> 7)) & 0x7f)? as u8,
        days_or: f[2] != "*" && f[4] != "*",
        times: vec![],
    })
}

fn parse_time(t: &str) -> Option<(u32, u32)> {
    let t = t.trim().trim_end_matches('h');
    let (h, m) = match t.split_once([':', '.']) {
        Some((h, m)) => (h.parse().ok()?, m.parse().ok()?),
        None => (t.parse().ok()?, 0),
    };
    (h < 24 && m < 60).then_some((h, m))
}

/// Reads a schedule: a five-field cron line, "every N minutes/hours" ("svakih N minuta/sati"), or
/// days and times: "weekdays at 17:00", "radnim danom u 9:30", "mon,wed,fri at 8:00, 14:00",
/// "svaki dan u 7", "vikendom u 10:00", "at 12:00".
pub fn parse(input: &str) -> Result<Spec, String> {
    let s = input.trim().to_lowercase();
    if s.is_empty() {
        return Err(String::new());
    }
    let words: Vec<&str> = s.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect();
    if s.split_whitespace().count() == 5 && s.split_whitespace().all(|w| w.chars().all(|c| c.is_ascii_digit() || "*/,-".contains(c) || c.is_alphabetic())) {
        if let Ok(c) = parse_cron(&s) {
            return Ok(Spec::Cron(c));
        }
    }
    // Intervals.
    let every = ["every", "svakih", "svaka", "svake", "svaki", "svakog"];
    if words.first().is_some_and(|w| every.contains(w)) {
        let (n, unit) = match words.get(1).and_then(|w| w.parse::<u32>().ok()) {
            Some(n) => (n, words.get(2).copied().unwrap_or("")),
            None => (1, words.get(1).copied().unwrap_or("")),
        };
        let minutes = if unit.starts_with("min") || unit == "m" {
            Some(n)
        } else if unit.starts_with("hour") || unit.starts_with("sat") || unit == "h" {
            Some(n * 60)
        } else {
            None
        };
        if let Some(m) = minutes {
            return if m == 0 || m > 7 * 24 * 60 { Err(input.into()) } else { Ok(Spec::Every(m)) };
        }
    }
    if s == "hourly" || s == "svaki sat" {
        return Ok(Spec::Every(60));
    }
    // Days, then "at"/"u", then times.
    let at = words.iter().position(|w| *w == "at" || *w == "u" || *w == "@").ok_or_else(|| input.to_string())?;
    let (day_words, time_words) = (&words[..at], &words[at + 1..]);
    if time_words.is_empty() {
        return Err(input.into());
    }
    let mut times = Vec::new();
    for t in time_words {
        let (h, m) = parse_time(t).ok_or_else(|| input.to_string())?;
        times.push(h * 60 + m);
    }
    times.sort();
    times.dedup();
    let mut weekdays = 0u8;
    let joined = day_words.join(" ");
    let every_day = ["", "daily", "every day", "svaki dan", "svakog dana", "svakodnevno", "dnevno"];
    if every_day.contains(&joined.as_str()) {
        weekdays = 0x7f;
    } else if ["weekdays", "every weekday", "radnim danom", "radnim danima", "radni dan", "radni dani", "svaki radni dan", "pon-pet", "mon-fri"].contains(&joined.as_str()) {
        weekdays = 0b0011_1110;
    } else if ["weekends", "weekend", "vikendom", "vikend", "every weekend"].contains(&joined.as_str()) {
        weekdays = 0b0100_0001;
    } else {
        for w in day_words.iter().filter(|w| !["every", "svaki", "svake", "svaku", "and", "i", "on"].contains(w)) {
            if let Some((a, b)) = w.split_once('-') {
                let range = format!("{}-{}", weekday_of(a).ok_or_else(|| input.to_string())?, weekday_of(b).ok_or_else(|| input.to_string())?);
                let bits = field(&range, 0, 6, false).map_err(|_| input.to_string())?;
                weekdays |= bits as u8;
            } else {
                weekdays |= 1 << weekday_of(w).ok_or_else(|| input.to_string())?;
            }
        }
    }
    if weekdays == 0 {
        return Err(input.into());
    }
    Ok(Spec::Cron(Cron { minutes: 0, hours: 0, days: !1, months: 0x1ffe, weekdays, days_or: false, times }))
}

fn date_matches(c: &Cron, d: NaiveDate) -> bool {
    if c.months & (1 << d.month()) == 0 {
        return false;
    }
    let dom = c.days & (1 << d.day()) != 0;
    let dow = c.weekdays & (1 << d.weekday().num_days_from_sunday()) != 0;
    if c.days_or {
        dom || dow
    } else {
        dom && dow
    }
}

/// The first run strictly after `after`. `anchor` is where "every N minutes" counts from.
pub fn next_after(spec: &Spec, after: NaiveDateTime, anchor: NaiveDateTime) -> Option<NaiveDateTime> {
    let after = after.with_second(0)?.with_nanosecond(0)?;
    match spec {
        Spec::Every(n) => {
            let step = Duration::minutes(*n as i64);
            let anchor = anchor.with_second(0)?.with_nanosecond(0)?;
            if anchor > after {
                return Some(anchor);
            }
            let k = (after - anchor).num_minutes() / *n as i64 + 1;
            Some(anchor + step * k as i32)
        }
        Spec::Cron(c) => {
            let mut day = after.date();
            for _ in 0..=366 * 5 {
                if date_matches(c, day) && !c.times.is_empty() {
                    for &t in &c.times {
                        let t = day.and_time(NaiveTime::from_hms_opt(t / 60, t % 60, 0)?);
                        if t > after {
                            return Some(t);
                        }
                    }
                } else if date_matches(c, day) {
                    for h in 0..24 {
                        if c.hours & (1 << h) == 0 {
                            continue;
                        }
                        for m in 0..60 {
                            if c.minutes & (1 << m) == 0 {
                                continue;
                            }
                            let t = day.and_time(NaiveTime::from_hms_opt(h, m, 0)?);
                            if t > after {
                                return Some(t);
                            }
                        }
                    }
                }
                day = day.succ_opt()?;
            }
            None
        }
    }
}

/// How many runs fell in (from, to], and the first of them.
pub fn runs_between(spec: &Spec, from: NaiveDateTime, to: NaiveDateTime, anchor: NaiveDateTime) -> Option<(NaiveDateTime, u32)> {
    let first = next_after(spec, from, anchor).filter(|t| *t <= to)?;
    let mut n = 1;
    let mut t = first;
    while n < 1000 {
        match next_after(spec, t, anchor) {
            Some(next) if next <= to => {
                n += 1;
                t = next;
            }
            _ => break,
        }
    }
    Some((first, n))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
    }
    fn next(when: &str, after: &str) -> String {
        let spec = parse(when).unwrap_or_else(|e| panic!("{when}: {e}"));
        next_after(&spec, at(after), at(after)).unwrap().format("%Y-%m-%d %H:%M").to_string()
    }

    // 2026-12-11 is a Friday.
    #[test]
    fn weekdays_skip_the_weekend() {
        assert_eq!(next("weekdays at 17:00", "2026-12-11 16:59"), "2026-12-11 17:00");
        assert_eq!(next("weekdays at 17:00", "2026-12-11 17:00"), "2026-12-14 17:00");
        assert_eq!(next("radnim danom u 17:00", "2026-12-12 09:00"), "2026-12-14 17:00");
        assert_eq!(next("vikendom u 10", "2026-12-11 12:00"), "2026-12-12 10:00");
    }

    #[test]
    fn daily_and_named_days() {
        assert_eq!(next("svaki dan u 7:30", "2026-12-11 08:00"), "2026-12-12 07:30");
        assert_eq!(next("at 12:00", "2026-12-11 08:00"), "2026-12-11 12:00");
        assert_eq!(next("mon,wed,fri at 8:00", "2026-12-11 08:00"), "2026-12-14 08:00");
        assert_eq!(next("pon i sri u 9.15", "2026-12-14 09:15"), "2026-12-16 09:15");
        assert_eq!(next("utorkom u 18h", "2026-12-11 08:00"), "2026-12-15 18:00");
        assert_eq!(next("tue-thu at 6:00", "2026-12-11 08:00"), "2026-12-15 06:00");
    }

    #[test]
    fn several_times_a_day() {
        assert_eq!(next("daily at 9:00, 17:00", "2026-12-11 09:00"), "2026-12-11 17:00");
        assert_eq!(next("daily at 9:00, 17:00", "2026-12-11 17:01"), "2026-12-12 09:00");
    }

    #[test]
    fn intervals_count_from_the_anchor() {
        let spec = parse("every 30 minutes").unwrap();
        assert_eq!(spec, Spec::Every(30));
        assert_eq!(next_after(&spec, at("2026-12-11 10:05"), at("2026-12-11 09:50")), Some(at("2026-12-11 10:20")));
        assert_eq!(next_after(&spec, at("2026-12-11 09:00"), at("2026-12-11 09:50")), Some(at("2026-12-11 09:50")));
        assert_eq!(parse("svakih 2 sata").unwrap(), Spec::Every(120));
        assert_eq!(parse("svakih 15 minuta").unwrap(), Spec::Every(15));
        assert_eq!(parse("every hour").unwrap(), Spec::Every(60));
        assert_eq!(parse("hourly").unwrap(), Spec::Every(60));
    }

    #[test]
    fn cron_lines() {
        assert_eq!(next("*/15 9-17 * * 1-5", "2026-12-11 17:50"), "2026-12-14 09:00");
        assert_eq!(next("*/15 9-17 * * 1-5", "2026-12-11 10:07"), "2026-12-11 10:15");
        assert_eq!(next("0 8 1 * *", "2026-12-11 08:00"), "2027-01-01 08:00");
        assert_eq!(next("30 6 * * sun", "2026-12-11 08:00"), "2026-12-13 06:30");
        assert_eq!(next("0 0 * * 7", "2026-12-11 08:00"), "2026-12-13 00:00");
        // Day of month and weekday both restricted: either matches.
        assert_eq!(next("0 12 15 * 1", "2026-12-11 08:00"), "2026-12-14 12:00");
        assert_eq!(next("0 0 29 2 *", "2026-12-11 08:00"), "2028-02-29 00:00");
    }

    #[test]
    fn rejects_nonsense() {
        for bad in ["", "sometimes", "weekdays", "at 25:00", "every 0 minutes", "foo at 9:00", "61 * * * *", "every 3 parsecs"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn counts_missed_runs() {
        let spec = parse("weekdays at 17:00").unwrap();
        let (first, n) = runs_between(&spec, at("2026-12-10 18:00"), at("2026-12-15 09:00"), at("2026-12-01 00:00")).unwrap();
        assert_eq!((first, n), (at("2026-12-11 17:00"), 2));
        assert!(runs_between(&spec, at("2026-12-11 17:00"), at("2026-12-11 18:00"), at("2026-12-01 00:00")).is_none());
    }
}
