use super::*;
use chrono::{Datelike, NaiveTime, SecondsFormat, TimeDelta, TimeZone};
use chrono_tz::Tz;

pub fn zone() -> Tz {
    iana_time_zone::get_timezone()
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(chrono_tz::UTC)
}

pub fn iso(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Millis, true)
}
pub fn date(value: &str) -> Result<DateTime<Utc>> {
    Ok(DateTime::parse_from_rfc3339(value)
        .context("Use an ISO date with a time zone")?
        .with_timezone(&Utc))
}

pub(crate) fn next(
    schedule: &Value,
    after: DateTime<Utc>,
    zone: Tz,
) -> Result<Option<DateTime<Utc>>> {
    Ok(match required(schedule, "type")? {
        "interval" => {
            let ms = schedule["everyMs"]
                .as_i64()
                .filter(|n| *n >= 60_000)
                .context("Minimum interval is one minute")?;
            let duration = TimeDelta::try_milliseconds(ms).context("Invalid interval")?;
            let at = after
                .checked_add_signed(duration)
                .context("Interval is too long")?;
            ensure!(at.year() <= 9999, "Interval is too long");
            Some(at)
        }
        "once" => {
            let at = date(required(schedule, "runAt")?)?;
            ensure!((0..=9999).contains(&at.year()), "Invalid year");
            (at > after).then_some(at)
        }
        "fixed_time" => {
            let time = NaiveTime::parse_from_str(required(schedule, "timeOfDay")?, "%H:%M")
                .context("Expected local time in HH:MM form")?;
            let days = schedule["weekdays"]
                .as_array()
                .map_or(&[][..], Vec::as_slice);
            ensure!(
                days.iter().all(|d| d.as_u64().is_some_and(|n| n <= 6)),
                "Invalid weekday"
            );
            let start = after.with_timezone(&zone).date_naive();
            let mut chosen = None;
            for offset in 0..=7 {
                let day = start + TimeDelta::days(offset);
                if !days.is_empty()
                    && !days
                        .iter()
                        .any(|d| *d == day.weekday().num_days_from_sunday())
                {
                    continue;
                }
                let local = day.and_time(time);
                // Choose the first occurrence in a repeated hour. For a gap,
                // shift by its duration, preserving minutes on either side.
                let candidate = zone
                    .from_local_datetime(&local)
                    .earliest()
                    .or_else(|| {
                        let before = zone
                            .from_local_datetime(&(local - TimeDelta::hours(3)))
                            .earliest()?;
                        before.checked_add_signed(TimeDelta::hours(3))
                    })
                    .context("Invalid local date")?
                    .with_timezone(&Utc);
                if candidate > after {
                    chosen = Some(candidate);
                    break;
                }
            }
            chosen
        }
        "webhook" => None,
        _ => bail!("Invalid schedule type"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn daylight_saving_and_weekday_edges() {
        let tz = chrono_tz::America::New_York;
        let input = json!({"type":"fixed_time","timeOfDay":"01:30","weekdays":[0]});
        let at = date("2026-11-01T05:32:00Z").unwrap();
        assert_eq!(
            next(&input, at, tz).unwrap(),
            Some(date("2026-11-08T06:30:00Z").unwrap())
        );
        let gap = json!({"type":"fixed_time","timeOfDay":"02:30"});
        assert_eq!(
            next(&gap, date("2026-03-08T05:00:00Z").unwrap(), tz).unwrap(),
            Some(date("2026-03-08T07:30:00Z").unwrap())
        );
        assert!(next(&json!({"type":"interval","everyMs":59999}), at, tz).is_err());
        assert!(
            next(
                &json!({"type":"once","runAt":"2026-02-30T00:00:00Z"}),
                at,
                tz
            )
            .is_err()
        );
    }
}
