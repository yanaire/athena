use athena_core::EngineError;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, iter::Peekable, str::Chars};

const MAX_ROWS: u64 = 100_000;
const MAX_COLUMNS: usize = 128;
pub(super) const MAX_INPUT: usize = 1 << 20;
pub(super) const MAX_RESULT: usize = 64 << 10;

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Summary {
    schema_version: u16,
    pub row_count: u64,
    columns: Vec<String>,
    statistics: Vec<Statistic>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Statistic {
    column: String,
    count: u64,
    missing: u64,
    non_numeric: u64,
    min: Option<f64>,
    max: Option<f64>,
    mean: Option<f64>,
}

impl Statistic {
    fn observe(&mut self, field: &str) {
        let field = field.trim();
        if field.is_empty() {
            self.missing += 1;
            return;
        }
        let Some(number) = field.parse::<f64>().ok().filter(|value| value.is_finite()) else {
            self.non_numeric += 1;
            return;
        };
        self.count += 1;
        let count = self.count as f64;
        self.min = Some(self.min.map_or(number, |previous| previous.min(number)));
        self.max = Some(self.max.map_or(number, |previous| previous.max(number)));
        self.mean = Some(match self.mean {
            None => number,
            Some(previous) if previous.is_sign_positive() == number.is_sign_positive() => {
                previous + (number - previous) / count
            }
            Some(previous) => previous * ((count - 1.0) / count) + number / count,
        });
    }
}

fn invalid(message: &'static str) -> EngineError {
    EngineError::new("invalid_csv", message)
}

pub(crate) fn check_args(column: Option<&str>) -> Result<(), EngineError> {
    if column
        .is_some_and(|value| value.trim().is_empty() || value.len() > 256 || value.contains('\0'))
    {
        return Err(invalid(
            "Expected a nonblank CSV column of at most 256 bytes.",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Start,
    Quoted,
    AfterQuote,
    Text,
}

fn add_field(row: &mut Vec<String>, field: &mut String) -> Result<(), EngineError> {
    if row.len() >= MAX_COLUMNS {
        return Err(invalid("CSV has too many columns."));
    }
    row.push(std::mem::take(field));
    Ok(())
}

fn record(chars: &mut Peekable<Chars<'_>>) -> Result<Option<Vec<String>>, EngineError> {
    let mut row = Vec::new();
    let mut field = String::new();
    let mut state = Field::Start;
    while let Some(ch) = chars.next() {
        if ch == '\0' {
            return Err(invalid("CSV cannot contain NUL."));
        }
        if state == Field::Quoted {
            if ch == '"' {
                if chars.next_if_eq(&'"').is_some() {
                    field.push('"');
                } else {
                    state = Field::AfterQuote;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        match ch {
            ',' | '\r' | '\n' => {
                add_field(&mut row, &mut field)?;
                state = Field::Start;
                if ch != ',' {
                    if ch == '\r' {
                        chars.next_if_eq(&'\n');
                    }
                    return Ok(Some(row));
                }
            }
            _ if state == Field::AfterQuote => {
                return Err(invalid("Unexpected character after a quoted CSV field."))
            }
            '"' if state == Field::Start => state = Field::Quoted,
            '"' => return Err(invalid("Unexpected quote in an unquoted CSV field.")),
            _ => {
                field.push(ch);
                state = Field::Text;
            }
        }
    }
    if state == Field::Quoted {
        return Err(invalid("Unclosed quoted CSV field."));
    }
    if row.is_empty() && state == Field::Start {
        return Ok(None);
    }
    add_field(&mut row, &mut field)?;
    Ok(Some(row))
}

fn valid_headers(columns: &[String]) -> bool {
    !columns.is_empty()
        && columns.len() <= MAX_COLUMNS
        && columns
            .iter()
            .all(|name| !name.trim().is_empty() && name.len() <= 256 && !name.contains('\0'))
        && columns.iter().collect::<HashSet<_>>().len() == columns.len()
}

pub(crate) fn calculate(csv: &[u8], column: Option<&str>) -> Result<Summary, EngineError> {
    check_args(column)?;
    if csv.is_empty() || csv.len() > MAX_INPUT {
        return Err(invalid("CSV input size is invalid."));
    }
    let csv = std::str::from_utf8(csv).map_err(|_| invalid("CSV input must be UTF-8."))?;
    let mut chars = csv
        .strip_prefix('\u{feff}')
        .unwrap_or(csv)
        .chars()
        .peekable();
    let columns = record(&mut chars)?
        .filter(|columns| valid_headers(columns))
        .ok_or_else(|| {
            invalid("CSV requires nonblank, unique header names of at most 256 bytes.")
        })?;
    let mut statistics: Vec<_> = columns
        .iter()
        .enumerate()
        .filter(|(_, name)| column.is_none_or(|selected| selected == *name))
        .map(|(index, name)| {
            (
                index,
                Statistic {
                    column: name.clone(),
                    count: 0,
                    missing: 0,
                    non_numeric: 0,
                    min: None,
                    max: None,
                    mean: None,
                },
            )
        })
        .collect();
    if statistics.is_empty() {
        return Err(invalid("Requested CSV column does not exist."));
    }
    let mut row_count = 0;
    while let Some(row) = record(&mut chars)? {
        row_count += 1;
        if row_count > MAX_ROWS || row.len() != columns.len() {
            return Err(invalid("CSV row or width exceeds the accepted shape."));
        }
        for (index, statistic) in &mut statistics {
            statistic.observe(&row[*index]);
        }
    }
    Ok(Summary {
        schema_version: 1,
        row_count,
        columns,
        statistics: statistics
            .into_iter()
            .map(|(_, statistic)| statistic)
            .collect(),
    })
}

impl Summary {
    pub(crate) fn conforms(&self, column: Option<&str>) -> bool {
        let expected = self
            .columns
            .iter()
            .filter(|name| column.is_none_or(|selected| selected == *name));
        self.schema_version == 1
            && self.row_count <= MAX_ROWS
            && valid_headers(&self.columns)
            && !self.statistics.is_empty()
            && self.statistics.iter().map(|stat| &stat.column).eq(expected)
            && self.statistics.iter().all(|stat| {
                stat.count
                    .checked_add(stat.missing)
                    .and_then(|n| n.checked_add(stat.non_numeric))
                    == Some(self.row_count)
                    && match (stat.count, stat.min, stat.mean, stat.max) {
                        (0, None, None, None) => true,
                        (1.., Some(min), Some(mean), Some(max)) => {
                            min.is_finite() && max.is_finite() && mean.is_finite() && min <= max
                        }
                        _ => false,
                    }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_legacy_header_row_and_measurement_semantics() {
        let summary = calculate("\u{feff}\"condition\",volts\r\n\"low, steady\",1\r\n\"high\r\nsteady\",3\r\nplain,\r\nword,error".as_bytes(), Some("volts")).unwrap();
        assert!(summary.conforms(Some("volts")));
        assert_eq!(summary.row_count, 4);
        assert_eq!(summary.statistics[0].mean, Some(2.0));
        assert_eq!(summary.statistics[0].missing, 1);
        assert_eq!(summary.statistics[0].non_numeric, 1);
        for invalid in [
            "a,a\n1,2",
            "a,b\n1",
            "a,b\n1,\"2\"x",
            "a\n\"unfinished",
            "a\n1\0",
        ] {
            assert!(calculate(invalid.as_bytes(), None).is_err(), "{invalid}");
        }
    }
}
