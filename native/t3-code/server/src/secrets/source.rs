use super::*;
use regex::Regex;
use std::{process::Command, sync::LazyLock};

static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"^op://[A-Za-z0-9._-](?:[A-Za-z0-9 ._-]*[A-Za-z0-9._-])?(?:/[A-Za-z0-9._-](?:[A-Za-z0-9 ._-]*[A-Za-z0-9._-])?){2,3}(?:\?[a-z-]+=[A-Za-z0-9_-]+)?$"
).unwrap()
});

fn account(provider: &Value) -> Result<&str> {
    ensure!(
        provider["kind"] == "one_password",
        "Unsupported secret manager"
    );
    let account = required(&provider["config"], "account")?;
    ensure!(
        account.len() <= 253
            && account.starts_with(|c: char| c.is_ascii_alphanumeric())
            && account
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
        "Invalid 1Password account"
    );
    Ok(account)
}
pub(crate) fn validate(providers: &Value) -> Result<()> {
    let map = providers.as_object().context("Invalid secret providers")?;
    ensure!(map.len() <= 64, "Too many secret providers");
    for (name, v) in map {
        ensure!(
            !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "Invalid provider id"
        );
        ensure!(
            required(v, "label")?.chars().count() <= 64,
            "Label is too long"
        );
        account(v)?;
    }
    Ok(())
}
pub(crate) fn resolve(host: &Host, source: &Value) -> Result<String> {
    let key = required(source, "provider")?;
    let reference = required(source, "reference")?;
    let config = host.database.settings()?;
    let provider = &config["secretProviders"][key];
    let account = account(provider)?;
    ensure!(
        reference.len() <= 1024 && REFERENCE.is_match(reference),
        "Use op://vault/item/field"
    );
    let binary = crate::config::executable("op").context("Install the 1Password CLI")?;
    let mut op = Command::new(binary);
    op.current_dir(&host.state).args([
        "--cache=false",
        "read",
        &format!("--account={account}"),
        "--no-newline",
        reference,
    ]);
    let bytes = crate::process::output(&mut op, &[], &[0], 45, MAX_SECRET, "1Password")
        .map_err(|_| anyhow!("Unable to retrieve this reference from 1Password"))?;
    let value = String::from_utf8(bytes).map_err(|_| anyhow!("Expected a text secret"))?;
    ensure!(!value.trim().is_empty(), "Empty secret");
    Ok(value)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn references_cannot_pass_cli_flags() {
        assert!(REFERENCE.is_match("op://vault/token 2/field"));
        assert!(REFERENCE.is_match("op://A/B/section/value?attribute=otp"));
        for s in [
            "--help",
            "op://a/x",
            "op://a/b/c\n",
            "op://{{a}}/b/c",
            "op://a/b/c/extra/invalid",
        ] {
            assert!(!REFERENCE.is_match(s));
        }
    }
}
