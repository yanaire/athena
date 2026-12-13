//! Local, read-only summaries from the existing v6 usage RPC. No provider
//! refresh or price lookup is triggered by a filter or metric change.
use crate::app::rows;
use crate::locale::{message, tr};
use chrono::{DateTime, Days, Duration as Delta, NaiveDate, SecondsFormat, Timelike, Utc};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum Period {
    PastDay,
    #[default]
    Week,
    Month,
    Quarter,
}

impl Period {
    fn days(self) -> u64 {
        match self {
            Self::PastDay => 1,
            Self::Week => 7,
            Self::Month => 30,
            Self::Quarter => 90,
        }
    }
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::PastDay => tr("Past 24h", "지난 24시간"),
            Self::Week => tr("7 days", "7일"),
            Self::Month => tr("30 days", "30일"),
            Self::Quarter => tr("90 days", "90일"),
        }
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum Metric {
    Cost,
    #[default]
    Tokens,
}

pub(super) struct Window {
    from: NaiveDate,
    to: NaiveDate,
    hours: Option<(DateTime<Utc>, DateTime<Utc>)>,
}

impl Window {
    pub(super) fn new(period: Period, now: DateTime<Utc>) -> Self {
        // Match usageFormat.makeWindow: round down to the minute, then
        // request the preceding 24 hours, with an exclusive upper bound.
        let end = now.with_second(0).unwrap().with_nanosecond(0).unwrap();
        let to = end.date_naive();
        if period == Period::PastDay {
            let first = end - Delta::hours(24);
            Self {
                from: first.date_naive(),
                to,
                hours: Some((first, end)),
            }
        } else {
            Self {
                from: to - Days::new(period.days() - 1),
                to,
                hours: None,
            }
        }
    }
    pub(super) fn input(&self) -> Value {
        let mut input = json!({"sinceDay": self.from.to_string(), "untilDay":self.to.to_string(),"timeZone":"UTC"});
        if let Some((from, to)) = self.hours {
            input["resolution"] = json!("hour");
            input["sinceTime"] = json!(from.to_rfc3339_opts(SecondsFormat::Millis, true));
            input["untilTime"] = json!(to.to_rfc3339_opts(SecondsFormat::Millis, true));
        } else {
            input["resolution"] = json!("day");
        }
        input
    }
    pub(super) fn label(&self) -> String {
        if let Some((from, to)) = self.hours {
            format!(
                "{} – {} · UTC",
                from.format("%Y-%m-%d %H:%M"),
                to.format("%Y-%m-%d %H:%M")
            )
        } else {
            format!("{} – {} · UTC", self.from, self.to)
        }
    }
    // v6 groups by the containing clock hour after filtering by time. A
    // minute-aligned window can contain *two partial edge hours*; keep both.
    pub(super) fn buckets(&self) -> Vec<(String, Amount)> {
        if let Some((from, to)) = self.hours {
            let first = from.with_minute(0).unwrap();
            (0..=24)
                .map(|n| first + Delta::hours(n))
                .take_while(|x| *x < to)
                .map(|x| (x.format("%Y-%m-%d %H:00").to_string(), Amount::default()))
                .collect()
        } else {
            (0..=(self.to - self.from).num_days())
                .map(|n| ((self.from + Delta::days(n)).to_string(), Amount::default()))
                .collect()
        }
    }
    pub(super) fn matches(&self, value: &Value) -> bool {
        value["contractVersion"] == 6
            && value["timeZone"] == "UTC"
            && value["sinceDay"] == self.from.to_string()
            && value["untilDay"] == self.to.to_string()
            && value["buckets"].is_array()
            && value["notModified"] != true
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Amount {
    pub(super) input: u128,
    pub(super) output: u128,
    pub(super) cost: f64,
    pub(super) known: u128,
    pub(super) unpriced: u128,
}
impl Amount {
    pub(super) fn read(bucket: &Value) -> Option<Self> {
        let totals = &bucket["totals"];
        let tokens = |field: &str| totals[field].as_u64().map(u128::from);
        let input = tokens("uncachedInputTokens")?
            + tokens("cachedInputTokens")?
            + tokens("cacheCreationTokens")?;
        let output = tokens("outputTokens")?;
        let unpriced = u128::from(bucket["unpricedRecords"].as_u64()?);
        let known = u128::from(bucket["records"].as_u64()?).checked_sub(unpriced)?;
        let cost = bucket["costUsd"].as_f64()?;
        // Reasoning is already counted in output. An unpriced call must
        // never be presented as a free call.
        (known + unpriced > 0 && cost.is_finite() && cost >= 0. && (known != 0 || cost == 0.))
            .then_some(Self {
                input,
                output,
                cost,
                known,
                unpriced,
            })
    }
    fn add(&mut self, b: Self) {
        self.input += b.input;
        self.output += b.output;
        self.known += b.known;
        self.unpriced += b.unpriced;
        self.cost += b.cost;
    }
    pub(super) fn number(&self, metric: Metric) -> Option<f64> {
        match metric {
            Metric::Tokens => Some((self.input + self.output) as f64),
            Metric::Cost if (self.known == 0 && self.unpriced != 0) || !self.cost.is_finite() => {
                None
            }
            Metric::Cost => Some(self.cost),
        }
    }
    pub(super) fn cost_label(&self) -> String {
        match self.number(Metric::Cost) {
            None => tr("Unpriced", "가격 미확인").into(),
            Some(n) if n > 0. && n < 0.0001 => "<$0.0001".into(),
            Some(n) => format!("${n:.4}"),
        }
    }
    pub(super) fn label(&self, metric: Metric) -> String {
        if metric == Metric::Cost {
            let mut label = self.cost_label();
            if self.unpriced > 0 && self.known > 0 {
                label.push_str(tr(" · partial", " · 일부"));
            }
            label
        } else {
            message!("{} tokens", "{} 토큰", self.input + self.output)
        }
    }
}

pub(super) struct Summary {
    pub(super) total: Amount,
    pub(super) series: Vec<(String, Amount)>,
    pub(super) models: BTreeMap<(String, String), Amount>,
}
impl Summary {
    pub(super) fn read(window: &Window, response: &Value, filter: &str) -> Option<Self> {
        if !window.matches(response) {
            return None;
        }
        let mut sum = Self {
            total: Amount::default(),
            series: window.buckets(),
            models: BTreeMap::new(),
        };
        let query = filter.trim().to_lowercase();
        for b in rows(response, "buckets") {
            let provider = b["provider"].as_str()?;
            let model = b["model"].as_str()?;
            let day = b["day"].as_str()?;
            let key = match window.hours {
                Some(_) => {
                    let dt = DateTime::parse_from_rfc3339(b["hourStart"].as_str()?)
                        .ok()?
                        .to_utc();
                    if dt.date_naive().to_string() != day
                        || dt.minute() != 0
                        || dt.second() != 0
                        || dt.nanosecond() != 0
                    {
                        return None;
                    }
                    dt.format("%Y-%m-%d %H:00").to_string()
                }
                None if b["hourStart"].is_null() => day.to_owned(),
                None => return None,
            };
            let at = sum
                .series
                .binary_search_by(|(name, _)| name.cmp(&key))
                .ok()?;
            let amount = Amount::read(b)?;
            if !query.is_empty()
                && !format!("{provider}  /  {model}")
                    .to_lowercase()
                    .contains(&query)
            {
                continue;
            }
            sum.total.add(amount);
            sum.series[at].1.add(amount);
            sum.models
                .entry((provider.into(), model.into()))
                .or_default()
                .add(amount);
        }
        Some(sum)
    }
}
