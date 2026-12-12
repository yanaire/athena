//! Usage belongs to the actual turn, not a count inferred from the transcript.
//! Price only records that carry a provider cost or an explicit model rate.
use super::*;
use crate::{digest, worker::Turn};
use chrono::{NaiveDate, Timelike};
use std::collections::BTreeSet;

const FIELDS: [&str; 5] = [
    "uncachedInputTokens",
    "cachedInputTokens",
    "cacheCreationTokens",
    "outputTokens",
    "reasoningTokens",
];

impl Turn {
    pub(crate) fn usage(&self, counts: [u64; 5], cost: Option<f64>) -> Result<()> {
        if counts.iter().all(|n| *n == 0) && cost.is_none() {
            return Ok(());
        }
        let mut totals = json!({});
        for (name, n) in FIELDS.into_iter().zip(counts) {
            totals[name] = json!(n);
        }
        let provider = match self.driver.as_str() {
            "claudeAgent" => "claude",
            other => other,
        };
        self.host.database.put("usage",&self.run,&json!({"threadId":self.thread,"runId":self.run,
            "provider":provider,"model":self.model,"at":now(),"totals":totals,"cost":cost.filter(|v|v.is_finite()&&*v>=0.)}))
    }

    pub(crate) fn codex_usage(&self, usage: &Value) -> Result<()> {
        let u = usage.get("last").unwrap_or(usage);
        let cached = bytes(u, "cachedInputTokens");
        self.usage(
            [
                bytes(u, "inputTokens").saturating_sub(cached),
                cached,
                0,
                bytes(u, "outputTokens"),
                bytes(u, "reasoningOutputTokens"),
            ],
            None,
        )
    }

    pub(crate) fn claude_usage(&self, frame: &Value) -> Result<()> {
        let u = &frame["usage"];
        self.usage(
            [
                bytes(u, "input_tokens"),
                bytes(u, "cache_read_input_tokens"),
                bytes(u, "cache_creation_input_tokens"),
                bytes(u, "output_tokens"),
                bytes(&u["output_tokens_details"], "thinking_tokens"),
            ],
            frame["total_cost_usd"].as_f64(),
        )
    }
}

#[derive(Default)]
struct Bucket {
    tokens: [u64; 5],
    unpriced: u64,
    unpriced_tokens: u64,
    count: u64,
    cost: f64,
    reported: bool,
    sessions: BTreeSet<String>,
}

impl Bucket {
    fn add(&mut self, row: &Value, rate: &Value) {
        self.count += 1;
        self.sessions
            .insert(row["threadId"].as_str().unwrap_or_default().into());
        let amounts = FIELDS.map(|name| bytes(&row["totals"], name));
        for (total, n) in self.tokens.iter_mut().zip(amounts) {
            *total = total.saturating_add(n);
        }
        if let Some(cost) = row["cost"].as_f64() {
            self.cost += cost;
            self.reported = true;
        } else if let (Some(input), Some(output)) = (
            rate["inputCostPerMillionTokens"].as_f64(),
            rate["outputCostPerMillionTokens"].as_f64(),
        ) {
            let prices = [
                input,
                rate["cacheReadCostPerMillionTokens"]
                    .as_f64()
                    .unwrap_or(input),
                rate["cacheWriteCostPerMillionTokens"]
                    .as_f64()
                    .unwrap_or(input),
                output,
            ];
            self.cost += prices
                .into_iter()
                .zip(amounts)
                .map(|(price, n)| price * n as f64 / 1_000_000.)
                .sum::<f64>();
        } else {
            self.unpriced += 1;
            self.unpriced_tokens = amounts[..4]
                .iter()
                .fold(self.unpriced_tokens, |a, b| a.saturating_add(*b));
        }
    }
}

impl Host {
    pub(super) fn usage_rates(&self) -> Result<Value> {
        let count = self.database.settings()?["usagePriceOverrides"]
            .as_object()
            .map_or(0, |m| m.len());
        Ok(
            json!({"status":if count==0{"unavailable"}else{"cached"},"source":"Profile pricing overrides","fetchedAt":null,"knownModels":count}),
        )
    }

    pub(super) fn usage_summary(&self, input: &Value) -> Result<Value> {
        let start = Instant::now();
        let tz = required(input, "timeZone")?
            .parse::<chrono_tz::Tz>()
            .context("Invalid time zone")?;
        let from = required(input, "sinceDay")?;
        let to = required(input, "untilDay")?;
        ensure!(
            from.parse::<NaiveDate>()? <= to.parse::<NaiveDate>()?,
            "Invalid date range"
        );
        let lower = input["sinceTime"]
            .as_str()
            .map(DateTime::parse_from_rfc3339)
            .transpose()?;
        let upper = input["untilTime"]
            .as_str()
            .map(DateTime::parse_from_rfc3339)
            .transpose()?;
        let hours = input["resolution"] == "hour";
        let pricing = self.database.settings()?["usagePriceOverrides"].clone();
        let mut grouped = BTreeMap::new();
        let mut sources = BTreeMap::<String, BTreeSet<String>>::new();
        for row in self.database.list("usage")? {
            let time = DateTime::parse_from_rfc3339(required(&row, "at")?)?;
            if lower.is_some_and(|min| time < min) || upper.is_some_and(|max| time >= max) {
                continue;
            }
            let day = time.with_timezone(&tz).date_naive().to_string();
            if day.as_str() < from || day.as_str() > to {
                continue;
            }
            let provider = required(&row, "provider")?;
            let model = required(&row, "model")?;
            let matches = |field: &str, default: bool| {
                input["modelFilter"][field]
                    .as_array()
                    .filter(|list| !list.is_empty())
                    .map_or(default, |list| {
                        list.iter().any(|f| {
                            f["model"] == model
                                && (!f["provider"].is_string() || f["provider"] == provider)
                        })
                    })
            };
            if !matches("include", true) || matches("exclude", false) {
                continue;
            }
            let local = time.with_timezone(&tz).fixed_offset();
            let hour = if hours {
                local
                    .with_minute(0)
                    .and_then(|t| t.with_second(0))
                    .and_then(|t| t.with_nanosecond(0))
                    .map(|h| h.to_utc().to_rfc3339())
            } else {
                None
            };
            let entry = grouped
                .entry((day, hour, provider.to_owned(), model.to_owned()))
                .or_insert_with(Bucket::default);
            let rate = pricing
                .get(format!("{provider}:{model}"))
                .unwrap_or(&pricing[model]);
            entry.add(&row, rate);
            sources
                .entry(provider.to_owned())
                .or_default()
                .insert(required(&row, "threadId")?.into());
        }
        let mut buckets = Vec::new();
        for ((day, hour, provider, model), b) in grouped {
            let mut totals = json!({});
            for (name, n) in FIELDS.into_iter().zip(b.tokens) {
                totals[name] = json!(n);
            }
            let mut v = json!({"day":day,"provider":provider,"model":model,"totals":totals,
                "costUsd":b.cost,"costSource":if b.reported{"providerReported"}else if b.unpriced==b.count{"unpriced"}else{"modelPriced"},
                "cacheSavingsUsd":0,"records":b.count,"unpricedRecords":b.unpriced,"unpricedTokens":b.unpriced_tokens,"sessions":b.sessions.len()});
            if let Some(hour) = hour {
                v["hourStart"] = json!(hour);
            }
            buckets.push(v);
        }
        let sources=sources.into_iter().map(|(provider,sessions)|json!({"status":"ok",
            "fingerprint":{"provider":provider,"hostId":self.database.environment,"resolvedHomePath":self.state,"volumeId":self.database.environment},
            "scannedFiles":1,"skippedFiles":0,"malformedRecords":0,"distinctSessions":sessions.len(),"message":null})).collect::<Vec<_>>();
        let revision = digest(serde_json::to_vec(&buckets)?);
        let unchanged = input["ifRevision"] == revision;
        if unchanged {
            buckets.clear();
        }
        let mut result = json!({"contractVersion":6,"readAt":now(),"timeZone":tz.name(),"sinceDay":from,"untilDay":to,
            "buckets":buckets,"sources":sources,"pricing":self.usage_rates()?,"scanDurationMs":start.elapsed().as_millis() as u64,
            "revision":revision,"modelFilter":input["modelFilter"]});
        if unchanged {
            result["notModified"] = json!(true);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_rates_do_not_report_a_free_turn_or_double_count_reasoning() {
        let mut bucket = Bucket::default();
        let data = json!({"threadId":"one","totals":{"outputTokens":40,"reasoningTokens":30,"cachedInputTokens":20}});
        bucket.add(&data, &Value::Null);
        assert_eq!(bucket.unpriced_tokens, 60);
        let price = json!({"inputCostPerMillionTokens":5.0,"outputCostPerMillionTokens":9.0,"cacheReadCostPerMillionTokens":1.});
        bucket.add(&data, &price);
        assert!((bucket.cost - 0.00038).abs() < 1e-10);
        assert_eq!(bucket.sessions.len(), 1);
    }
}
