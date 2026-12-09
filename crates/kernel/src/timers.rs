//! When a scheduled job runs: the schedule forms `starlings jobs add` and
//! the `schedule_job` tool accept, and the next run time of each.
//!
//! Linux analogue: the crontab format `crond` reads and the kernel timers
//! (`kernel/time`) that fire at a computed expiry. The jobs themselves are
//! rows of the kernel database (`context/scheduled_jobs.rs`); the loop that
//! runs them lives in a user-space host (`starlings gateway`), as `crond`
//! does.
//!
//! Accepted forms (case-insensitive):
//!
//! - a five-field cron expression: `0 9 * * 1-5`, names allowed (`mon-fri`);
//! - an interval: `30m`, `every 2h`, `every 1d`, `hourly`, `daily`;
//! - a day and time: `every day at 9am`, `every monday 9:30`,
//!   `weekdays at 18:00`;
//! - once: `in 45m`, `at 2026-12-24 09:00` or an RFC 3339 / ISO time.
//!
//! Times without a zone are local time.

use chrono::{
    DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc,
};

/// A parsed schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Schedule {
    /// Every `minutes` minutes.
    Interval(u32),
    /// A cron expression.
    Cron(CronExpr),
    /// Once, at this instant.
    Once(DateTime<Utc>),
}

/// A five-field cron expression as bit sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronExpr {
    text: String,
    minutes: u64,
    hours: u32,
    days: u32,
    months: u16,
    weekdays: u8,
    days_restricted: bool,
    weekdays_restricted: bool,
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

fn field(text: &str, low: u32, high: u32, names: &[&str]) -> Result<u64, String> {
    let value = |token: &str| -> Result<u32, String> {
        if let Some(index) = names
            .iter()
            .position(|name| token.eq_ignore_ascii_case(name))
        {
            return Ok(index as u32 + low);
        }
        token
            .parse::<u32>()
            .map_err(|_| format!("'{token}' is not a number"))
    };
    // Day of week 7 is Sunday, as in most crons.
    let top = if names.len() == WEEKDAYS.len() {
        7
    } else {
        high
    };
    let mut bits = 0u64;
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => (
                range,
                step.parse::<u32>()
                    .ok()
                    .filter(|step| *step > 0)
                    .ok_or_else(|| format!("bad step in '{part}'"))?,
            ),
            None => (part, 1),
        };
        let (start, end) = if range == "*" {
            (low, high)
        } else if let Some((start, end)) = range.split_once('-') {
            (value(start)?, value(end)?)
        } else {
            let start = value(range)?;
            (start, if part.contains('/') { high } else { start })
        };
        if start < low || end > top || start > end {
            return Err(format!("'{part}' is outside {low}-{high}"));
        }
        for current in (start..=end).step_by(step as usize) {
            bits |= 1 << (if current == 7 && top == 7 { 0 } else { current });
        }
    }
    Ok(bits)
}

impl CronExpr {
    /// Parse `minute hour day-of-month month day-of-week`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let fields: Vec<&str> = text.split_whitespace().collect();
        if fields.len() != 5 {
            return Err("a cron expression has five fields: minute hour day month weekday".into());
        }
        Ok(Self {
            text: fields.join(" "),
            minutes: field(fields[0], 0, 59, &[])?,
            hours: field(fields[1], 0, 23, &[])? as u32,
            days: field(fields[2], 1, 31, &[])? as u32,
            months: field(fields[3], 1, 12, &MONTHS)? as u16,
            weekdays: field(fields[4], 0, 6, &WEEKDAYS)? as u8,
            days_restricted: fields[2] != "*",
            weekdays_restricted: fields[4] != "*",
        })
    }

    /// The expression, normalised.
    pub fn text(&self) -> &str {
        &self.text
    }

    fn date_matches(&self, date: NaiveDate) -> bool {
        if self.months & (1 << date.month()) == 0 {
            return false;
        }
        let day = self.days & (1 << date.day()) != 0;
        let weekday = self.weekdays & (1 << date.weekday().num_days_from_sunday()) != 0;
        match (self.days_restricted, self.weekdays_restricted) {
            (true, true) => day || weekday,
            (true, false) => day,
            (false, true) => weekday,
            (false, false) => true,
        }
    }

    /// The first matching minute strictly after `after`, in `zone`.
    pub fn next_after<Tz: TimeZone>(
        &self,
        after: DateTime<Utc>,
        zone: &Tz,
    ) -> Option<DateTime<Utc>> {
        let start = after.with_timezone(zone).naive_local() + Duration::minutes(1);
        let start = start.with_second(0)?.with_nanosecond(0)?;
        let mut date = start.date();
        // Four years cover every day-of-month and weekday combination.
        for _ in 0..(366 * 4 + 1) {
            if self.date_matches(date) {
                for hour in (0..24).filter(|hour| self.hours & (1 << hour) != 0) {
                    for minute in (0..60).filter(|minute| self.minutes & (1 << minute) != 0) {
                        let candidate: NaiveDateTime = date.and_hms_opt(hour, minute, 0)?;
                        if candidate < start {
                            continue;
                        }
                        // A local time skipped by a clock change does not exist.
                        if let Some(instant) = zone.from_local_datetime(&candidate).earliest() {
                            return Some(instant.with_timezone(&Utc));
                        }
                    }
                }
            }
            date = date.succ_opt()?;
        }
        None
    }
}

/// Minutes in a duration such as `30m`, `2 hours`, `1d` or a bare `hour`.
fn duration_minutes(text: &str) -> Option<u32> {
    let text = text.trim();
    let split = text
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let count: u32 = if number.is_empty() {
        1
    } else {
        number.parse().ok()?
    };
    let unit = match unit.trim() {
        "m" | "min" | "mins" | "minute" | "minutes" => 1,
        "h" | "hr" | "hrs" | "hour" | "hours" => 60,
        "d" | "day" | "days" => 24 * 60,
        "w" | "week" | "weeks" => 7 * 24 * 60,
        _ => return None,
    };
    count.checked_mul(unit).filter(|minutes| *minutes > 0)
}

/// `9am`, `9:30 pm`, `21:00`, `noon`, `midnight` as (hour, minute).
fn clock_time(text: &str) -> Option<(u32, u32)> {
    let text = text.trim().replace(' ', "");
    match text.as_str() {
        "noon" => return Some((12, 0)),
        "midnight" => return Some((0, 0)),
        _ => {}
    }
    let (clock, offset) = if let Some(clock) = text.strip_suffix("am") {
        (clock, Some(0))
    } else if let Some(clock) = text.strip_suffix("pm") {
        (clock, Some(12))
    } else {
        (text.as_str(), None)
    };
    let (hour, minute) = match clock.split_once(':') {
        Some((hour, minute)) => (hour.parse::<u32>().ok()?, minute.parse::<u32>().ok()?),
        None => (clock.parse::<u32>().ok()?, 0),
    };
    let hour = match offset {
        Some(offset) if (1..=12).contains(&hour) => hour % 12 + offset,
        Some(_) => return None,
        None => hour,
    };
    (hour < 24 && minute < 60).then_some((hour, minute))
}

/// `every <days> [at] <time>` as a cron expression.
fn day_and_time(rest: &str) -> Option<String> {
    let tokens: Vec<String> = rest
        .replace(',', " ")
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let first = tokens.first()?;
    let (weekdays, used) = match first.as_str() {
        "day" | "daily" => ("*".to_string(), 1),
        "weekday" | "weekdays" => ("1-5".to_string(), 1),
        "weekend" | "weekends" => ("0,6".to_string(), 1),
        _ => {
            let mut days = Vec::new();
            let mut used = 0;
            for token in &tokens {
                if token == "and" {
                    used += 1;
                    continue;
                }
                let Some(index) = WEEKDAYS
                    .iter()
                    .position(|day| token.starts_with(day) && token.len() <= 9)
                else {
                    break;
                };
                days.push(index.to_string());
                used += 1;
            }
            if days.is_empty() {
                return None;
            }
            (days.join(","), used)
        }
    };
    let mut time = &tokens[used..];
    if time.first().map(String::as_str) == Some("at") {
        time = &time[1..];
    }
    if time.is_empty() {
        return None;
    }
    let (hour, minute) = clock_time(&time.join(" "))?;
    Some(format!("{minute} {hour} * * {weekdays}"))
}

fn local_instant(text: &str) -> Option<DateTime<Utc>> {
    if let Ok(instant) = DateTime::parse_from_rfc3339(text) {
        return Some(instant.with_timezone(&Utc));
    }
    let text = text.replace('T', " ");
    ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"]
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(&text, format).ok())
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map(|instant| instant.with_timezone(&Utc))
}

impl Schedule {
    /// Parse a schedule as typed by a person or a model, relative to `now`.
    pub fn parse(text: &str, now: DateTime<Utc>) -> Result<Self, String> {
        let lower = text.trim().to_ascii_lowercase();
        let hint = "use a cron expression (`0 9 * * 1-5`), an interval (`every 30m`), \
                    a day and time (`every monday at 9am`) or a time (`in 2h`, `at 2026-12-24 09:00`)";
        if lower.is_empty() {
            return Err(format!("the schedule is empty: {hint}"));
        }
        match lower.as_str() {
            "hourly" => return Ok(Self::Interval(60)),
            "daily" => return Ok(Self::Interval(24 * 60)),
            "weekly" => return Ok(Self::Interval(7 * 24 * 60)),
            _ => {}
        }
        if let Some(rest) = lower.strip_prefix("in ") {
            let minutes = duration_minutes(rest)
                .ok_or_else(|| format!("'{rest}' is not a duration: {hint}"))?;
            return Ok(Self::Once(now + Duration::minutes(i64::from(minutes))));
        }
        if let Some(rest) = lower.strip_prefix("at ") {
            return local_instant(rest.trim())
                .map(Self::Once)
                .ok_or_else(|| format!("'{rest}' is not a date and time (YYYY-MM-DD HH:MM)"));
        }
        if let Some(instant) = local_instant(text.trim()) {
            return Ok(Self::Once(instant));
        }
        let rest = lower.strip_prefix("every ").unwrap_or(&lower);
        if let Some(expression) = day_and_time(rest) {
            return CronExpr::parse(&expression).map(Self::Cron);
        }
        if let Some(minutes) = duration_minutes(rest) {
            return Ok(Self::Interval(minutes));
        }
        if lower.split_whitespace().count() == 5 {
            return CronExpr::parse(&lower).map(Self::Cron);
        }
        Err(format!("'{}' is not a schedule: {hint}", text.trim()))
    }

    /// The stored form, read back by [`from_spec`](Self::from_spec).
    pub fn spec(&self) -> String {
        match self {
            Self::Interval(minutes) => format!("interval:{minutes}"),
            Self::Cron(expression) => format!("cron:{}", expression.text()),
            Self::Once(instant) => format!("once:{}", rfc3339(*instant)),
        }
    }

    /// Read a stored form.
    pub fn from_spec(spec: &str) -> Result<Self, String> {
        match spec.split_once(':') {
            Some(("interval", minutes)) => minutes
                .parse()
                .map(Self::Interval)
                .map_err(|_| format!("bad interval '{minutes}'")),
            Some(("cron", expression)) => CronExpr::parse(expression).map(Self::Cron),
            Some(("once", instant)) => DateTime::parse_from_rfc3339(instant)
                .map(|instant| Self::Once(instant.with_timezone(&Utc)))
                .map_err(|error| error.to_string()),
            _ => Err(format!("unknown schedule '{spec}'")),
        }
    }

    /// The first run strictly after `after`; `None` when a one-off time has
    /// passed.
    pub fn next_after(&self, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match self {
            Self::Interval(minutes) => Some(after + Duration::minutes(i64::from(*minutes))),
            Self::Cron(expression) => expression.next_after(after, &Local),
            Self::Once(instant) => (*instant > after).then_some(*instant),
        }
    }

    /// Whether the job runs more than once.
    pub fn recurring(&self) -> bool {
        !matches!(self, Self::Once(_))
    }

    /// In words, for lists.
    pub fn describe(&self) -> String {
        match self {
            Self::Interval(minutes) if minutes % (24 * 60) == 0 => {
                format!("every {}d", minutes / (24 * 60))
            }
            Self::Interval(minutes) if minutes % 60 == 0 => format!("every {}h", minutes / 60),
            Self::Interval(minutes) => format!("every {minutes}m"),
            Self::Cron(expression) => format!("cron {}", expression.text()),
            Self::Once(instant) => format!(
                "once at {}",
                instant.with_timezone(&Local).format("%Y-%m-%d %H:%M")
            ),
        }
    }
}

/// The timestamp format of job rows: RFC 3339 in UTC to the second, which
/// sorts as text.
pub fn rfc3339(instant: DateTime<Utc>) -> String {
    instant.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// What a host does with a run that was due at `due` when it looks at
/// `now`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    /// Run it; the job's next run is then `next` (computed from `now`, so a
    /// stopped host catches up once rather than once per missed slot).
    Run(Option<DateTime<Utc>>),
    /// A one-off job more than [`ONE_OFF_GRACE`] late: skip it.
    Skip,
}

/// See [`Due`].
pub fn after_run(schedule: &Schedule, due: DateTime<Utc>, now: DateTime<Utc>) -> Due {
    match schedule {
        Schedule::Once(_) if now - due > ONE_OFF_GRACE => Due::Skip,
        Schedule::Once(_) => Due::Run(None),
        schedule => Due::Run(schedule.next_after(now.max(due))),
    }
}

/// A new job row for `schedule`, due at its first run after `now`.
///
/// `deliver` names where results go as `<platform>:<target>` (for example
/// `telegram:123456`); which platforms exist is the host's business.
pub fn new_job(
    tenant: &str,
    schedule: &str,
    prompt: &str,
    deliver: Option<String>,
    created_by: &str,
    now: DateTime<Utc>,
) -> Result<crate::context::ScheduledJob, String> {
    let parsed = Schedule::parse(schedule, now)?;
    let next = parsed
        .next_after(now)
        .ok_or_else(|| "that time has already passed".to_string())?;
    if prompt.trim().is_empty() {
        return Err("the prompt is empty".into());
    }
    if let Some(target) = &deliver {
        let valid = target.split_once(':').is_some_and(|(platform, rest)| {
            !platform.is_empty()
                && platform.bytes().all(|byte| byte.is_ascii_lowercase())
                && !rest.trim().is_empty()
        });
        if !valid {
            return Err(format!(
                "'{target}' is not a delivery target: use <platform>:<chat>, for example telegram:123456"
            ));
        }
    }
    Ok(crate::context::ScheduledJob {
        id: uuid::Uuid::new_v4().simple().to_string()[..8].to_string(),
        tenant_id: tenant.to_string(),
        schedule: schedule.trim().to_string(),
        spec: parsed.spec(),
        prompt: prompt.to_string(),
        deliver,
        paused: false,
        next_run_at: Some(rfc3339(next)),
        last_run_at: None,
        last_status: None,
        last_output: None,
        run_count: 0,
        created_at: rfc3339(now),
        created_by: created_by.to_string(),
        agent_id: None,
    })
}

/// How late a one-off job may start.
pub const ONE_OFF_GRACE: Duration = Duration::minutes(2);

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn cron_expressions_find_the_next_minute() {
        let weekdays = CronExpr::parse("0 9 * * mon-fri").unwrap();
        // Saturday 2026-12-12 10:00 UTC -> Monday 09:00.
        assert_eq!(
            weekdays.next_after(at("2026-12-12T10:00:00Z"), &Utc),
            Some(at("2026-12-14T09:00:00Z"))
        );
        let steps = CronExpr::parse("*/15 * * * *").unwrap();
        assert_eq!(
            steps.next_after(at("2026-12-12T10:07:30Z"), &Utc),
            Some(at("2026-12-12T10:15:00Z"))
        );
        // Strictly after: a run at 10:15 does not find 10:15 again.
        assert_eq!(
            steps.next_after(at("2026-12-12T10:15:00Z"), &Utc),
            Some(at("2026-12-12T10:30:00Z"))
        );
        let sunday = CronExpr::parse("30 8 * * 7").unwrap();
        assert_eq!(
            sunday.next_after(at("2026-12-12T10:00:00Z"), &Utc),
            Some(at("2026-12-13T08:30:00Z"))
        );
        // Day of month or weekday when both are restricted.
        let either = CronExpr::parse("0 0 1 * 1").unwrap();
        assert_eq!(
            either.next_after(at("2026-12-12T10:00:00Z"), &Utc),
            Some(at("2026-12-14T00:00:00Z"))
        );
        let leap = CronExpr::parse("0 12 29 2 *").unwrap();
        assert_eq!(
            leap.next_after(at("2026-12-12T10:00:00Z"), &Utc),
            Some(at("2028-02-29T12:00:00Z"))
        );
        for bad in [
            "* * *",
            "60 * * * *",
            "* 24 * * *",
            "* * 0 * *",
            "* * * 13 *",
            "*/0 * * * *",
        ] {
            assert!(CronExpr::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn natural_schedules_parse_to_intervals_crons_and_one_off_times() {
        let now = at("2026-12-12T10:00:00Z");
        let parse = |text: &str| Schedule::parse(text, now).unwrap();
        assert_eq!(parse("30m"), Schedule::Interval(30));
        assert_eq!(parse("every 2 hours"), Schedule::Interval(120));
        assert_eq!(parse("every day"), Schedule::Interval(1440));
        assert_eq!(parse("hourly"), Schedule::Interval(60));
        assert_eq!(parse("every day at 9am").spec(), "cron:0 9 * * *");
        assert_eq!(parse("every monday 9:30pm").spec(), "cron:30 21 * * 1");
        assert_eq!(parse("weekdays at 18:00").spec(), "cron:0 18 * * 1-5");
        assert_eq!(
            parse("every mon, wed and fri at noon").spec(),
            "cron:0 12 * * 1,3,5"
        );
        assert_eq!(parse("0 9 * * 1-5").spec(), "cron:0 9 * * 1-5");
        assert_eq!(parse("in 45m"), Schedule::Once(at("2026-12-12T10:45:00Z")));
        assert_eq!(
            parse("2026-12-24T09:00:00Z"),
            Schedule::Once(at("2026-12-24T09:00:00Z"))
        );
        for bad in [
            "",
            "sometimes",
            "every 0m",
            "in soon",
            "at tomorrow",
            "every monday at 25:00",
        ] {
            assert!(Schedule::parse(bad, now).is_err(), "{bad}");
        }
        for text in ["every 90m", "0 9 * * 1-5", "in 1h"] {
            let schedule = parse(text);
            assert_eq!(Schedule::from_spec(&schedule.spec()).unwrap(), schedule);
        }
    }

    #[test]
    fn a_stopped_host_catches_up_once_and_skips_stale_one_off_jobs() {
        let due = at("2026-12-12T09:00:00Z");
        let now = at("2026-12-12T15:10:00Z");
        // Six missed hourly slots: one run now, the next an hour from now.
        assert_eq!(
            after_run(&Schedule::Interval(60), due, now),
            Due::Run(Some(at("2026-12-12T16:10:00Z")))
        );
        assert_eq!(after_run(&Schedule::Once(due), due, now), Due::Skip);
        assert_eq!(
            after_run(&Schedule::Once(due), due, due + Duration::seconds(30)),
            Due::Run(None)
        );
    }
}
