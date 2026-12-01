use athena_core::{EngineError, ToolCall, ToolDefinition};
use serde_json::{json, Value};

pub(crate) const NAME: &str = "descriptive_stats";
const MAX_VALUES: usize = 4096;

pub(crate) fn definition() -> ToolDefinition {
    ToolDefinition {
        name: NAME.to_string(),
        description: "Compute count, minimum, maximum and arithmetic mean of the supplied numbers."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {"values": {"type": "array", "items": {"type":"number"}, "minItems":1, "maxItems": MAX_VALUES}},
            "required":["values"], "additionalProperties":false
        }),
    }
}

pub(crate) fn parse(call: &ToolCall) -> Result<Vec<f64>, EngineError> {
    let invalid = || {
        EngineError::new(
            "invalid_arguments",
            "Expected only a nonempty, bounded array of finite numbers in values",
        )
    };
    let arguments = call
        .arguments
        .as_object()
        .filter(|args| args.len() == 1)
        .ok_or_else(invalid)?;
    let values = arguments
        .get("values")
        .and_then(Value::as_array)
        .filter(|values| (1..=MAX_VALUES).contains(&values.len()))
        .ok_or_else(invalid)?;
    values
        .iter()
        .map(|value| value.as_f64().filter(|n| n.is_finite()).ok_or_else(invalid))
        .collect()
}

pub fn execute(numbers: &[f64]) -> Result<Value, EngineError> {
    if !(1..=MAX_VALUES).contains(&numbers.len()) || !numbers.iter().all(|n| n.is_finite()) {
        return Err(EngineError::new(
            "invalid_arguments",
            "Expected a nonempty, bounded array of finite numbers",
        ));
    }
    let min = numbers.iter().copied().fold(f64::INFINITY, f64::min);
    let max = numbers.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mean = mean(numbers, min, max);
    Ok(json!({"count":numbers.len(), "min":min, "max":max, "mean":mean}))
}

// Compensated summation retains small residuals when positive and negative
// observations cancel. Rescale only when summing their original magnitudes overflows.
fn mean(values: &[f64], min: f64, max: f64) -> f64 {
    let accumulate = |scale: f64| {
        let mut sum = 0.0_f64;
        let mut correction = 0.0_f64;
        for &value in values {
            let sample = value / scale;
            let next = sum + sample;
            correction += if sum.abs() >= sample.abs() {
                (sum - next) + sample
            } else {
                (sample - next) + sum
            };
            sum = next;
        }
        ((sum + correction) / values.len() as f64) * scale
    };
    let estimate = accumulate(1.0);
    if estimate.is_finite() {
        estimate.clamp(min, max)
    } else {
        accumulate(min.abs().max(max.abs())).clamp(min, max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finite_extremes_and_cancellation_remain_representable() {
        assert_eq!(mean(&[f64::MAX; 4], f64::MAX, f64::MAX), f64::MAX);
        assert_eq!(mean(&[-1e308, 1.0, 1e308], -1e308, 1e308), 1.0 / 3.0);
        assert_eq!(mean(&[5e-324, 5e-324], 5e-324, 5e-324), 5e-324);
    }
}
