use serde_json::Value;

#[cfg(target_os = "macos")]
pub(super) const PROFILE: &str = "/Library/Managed Preferences/com.t3tools.t3code.plist";

fn without_metadata(mut value: Value) -> Value {
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|key, _| !key.starts_with("Payload") && !key.starts_with('_'));
    }
    value
}

// Accept direct preferences and the exact, single-entry Managed Client
// wrapper. Extra keys or entries must survive to fail schema validation.
fn unwrap_profile(value: Value) -> Value {
    let mut value = without_metadata(value);
    if let Some(root) = value.as_object_mut()
        && root.len() == 1
        && let Some(entries) = root.get_mut("Forced").and_then(Value::as_array_mut)
        && let [entry] = entries.as_mut_slice()
        && let Some(wrapper) = entry.as_object_mut()
        && wrapper.len() == 1
        && let Some(inner) = wrapper.remove("mcx_preference_settings")
    {
        return without_metadata(inner);
    }
    value
}

#[cfg(target_os = "macos")]
fn decode(data: &[u8]) -> anyhow::Result<Value> {
    use anyhow::{Context, Result, bail};
    use plist::Value as P;
    fn convert(value: P) -> Result<Value> {
        Ok(match value {
            P::String(v) => Value::String(v),
            P::Boolean(v) => Value::Bool(v),
            P::Integer(v) => serde_json::to_value(v)?,
            P::Real(v) if v.is_finite() => Value::from(v),
            P::Array(v) => Value::Array(v.into_iter().map(convert).collect::<Result<_>>()?),
            P::Dictionary(v) => Value::Object(
                v.into_iter()
                    .map(|(key, value)| Ok((key, convert(value)?)))
                    .collect::<Result<_>>()?,
            ),
            _ => bail!("the profile contains a value that JSON cannot represent"),
        })
    }
    let plist = P::from_reader(std::io::Cursor::new(data)).context("the profile cannot be read")?;
    Ok(unwrap_profile(convert(plist)?))
}

#[cfg(target_os = "macos")]
pub(super) fn read() -> anyhow::Result<Option<Value>> {
    super::read_file(std::path::Path::new(PROFILE))?
        .as_deref()
        .map(decode)
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::Policy;
    use serde_json::json;

    #[test]
    fn reads_direct_and_forced_preferences_without_merging() {
        let doc = json!({"schemaVersion":1, "organization":"Lab"});
        let mut profile = doc.clone();
        profile["_manualProfile"] = json!(true);
        profile["PayloadUUID"] = json!("id");
        assert_eq!(unwrap_profile(profile.clone()), doc);
        let entry = json!({"mcx_preference_settings":profile});
        assert_eq!(
            unwrap_profile(json!({"Forced":[entry], "PayloadUUID":"id"})),
            doc
        );
        for invalid in [
            json!({"Forced":[entry,entry]}),
            json!({"Forced":[entry], "limits":{"telemetry":false}}),
            json!({"Forced":[{"mcx_preference_settings":profile, "extra":true}]}),
        ] {
            assert!(Policy::read("profile".into(), unwrap_profile(invalid)).is_err());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn reads_xml_and_binary_without_invoking_profile_tools() -> anyhow::Result<()> {
        let data = json!({"schemaVersion":1,"organization":"연구실", "limits":{"telemetry":false}});
        let mut xml = vec![];
        let mut binary = vec![];
        plist::to_writer_xml(&mut xml, &data)?;
        plist::to_writer_binary(&mut binary, &data)?;
        assert_eq!(decode(&xml)?, data);
        assert_eq!(decode(&binary)?, data);
        assert!(decode(b"bad plist").is_err());
        Ok(())
    }
}
