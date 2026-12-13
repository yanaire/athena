//! A native config can contain both an inherited rule and the explicit
//! unassignment that replaced it. The latter uses a literal `when: "false"`.
//! It isn't a veto on other commands, keys or custom contexts.
use super::{Modifiers, Value, fits};
use std::sync::LazyLock;

static DEFAULTS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../server/contracts/keybindings.json"))
        .expect("generated shortcuts")
});

#[derive(Default)]
pub(super) struct Decision<'a> {
    pub(super) active: Option<&'a Value>,
    // The first applicable default suppressed *before* the winning rule.
    pub(super) removed: Option<&'a Value>,
}

pub(super) fn resolve<'a>(
    rules: &'a [Value],
    key: &str,
    modifiers: Modifiers,
    requires_modifier: bool,
    applies: impl Fn(&Value) -> bool,
) -> Decision<'a> {
    // Walk in the normal precedence order. A later re-registration wins,
    // including a reset to exactly the original default. No heap allocation
    // or default-table access on the usual path without a matching marker.
    let mut decision = Decision::default();
    let mut disabled: Vec<&Value> = Vec::new();
    for rule in rules.iter().rev() {
        if !fits(rule, key, modifiers, requires_modifier) {
            continue;
        }
        let condition = &rule["whenAst"];
        if condition["type"] == "identifier" && condition["name"] == "false" {
            disabled.push(rule);
            continue;
        }
        if !applies(condition) {
            continue;
        }
        if disabled
            .iter()
            .any(|d| d["command"] == rule["command"] && d["shortcut"] == rule["shortcut"])
            && DEFAULTS.contains(rule)
        {
            decision.removed.get_or_insert(rule);
            continue;
        }
        decision.active = Some(rule);
        break;
    }
    decision
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn off(mut b: Value) -> Value {
        b["whenAst"] = json!({"type":"identifier","name":"false"});
        b
    }

    #[test]
    fn unassign_only_the_inherited_rule_and_honor_re_registration() {
        for rule in DEFAULTS.iter() {
            let k = &rule["shortcut"];
            let platform = k["modKey"] == true;
            let mac = cfg!(target_os = "macos");
            let m = Modifiers {
                ctrl: k["ctrlKey"] == true || (platform && !mac),
                mac_cmd: k["metaKey"] == true || (platform && mac),
                alt: k["altKey"] == true,
                shift: k["shiftKey"] == true,
                command: platform,
            };
            let find = |rules: &[Value]| {
                resolve(rules, k["key"].as_str().unwrap(), m, false, |_| true)
                    .active
                    .cloned()
            };
            let mut rules = vec![rule.clone()];
            assert_eq!(find(&rules).as_ref(), Some(rule));
            rules.push(off(rule.clone()));
            assert_eq!(find(&rules), None);
            rules.push(rule.clone());
            assert_eq!(find(&rules).as_ref(), Some(rule));
        }
    }

    #[test]
    fn unassign_keeps_siblings_other_commands_and_custom_contexts() {
        let new = DEFAULTS
            .iter()
            .find(|b| b["command"] == "chat.new" && b["shortcut"]["key"] == "n")
            .unwrap();
        let sibling = DEFAULTS
            .iter()
            .find(|b| b["command"] == "chat.new" && b["shortcut"]["key"] == "o")
            .unwrap();
        let mut custom = new.clone();
        custom["whenAst"] = json!({"type":"identifier","name":"editableFocus"});
        let other = DEFAULTS
            .iter()
            .find(|b| b["command"] == "terminal.new")
            .unwrap();
        let mut rules = vec![
            other.clone(),
            new.clone(),
            sibling.clone(),
            custom.clone(),
            off(new.clone()),
        ];
        let m = Modifiers {
            command: true,
            ctrl: !cfg!(target_os = "macos"),
            mac_cmd: cfg!(target_os = "macos"),
            ..Default::default()
        };
        assert_eq!(
            resolve(&rules, "n", m, false, |_| true).active,
            Some(&custom)
        );
        assert_eq!(
            resolve(&rules, "n", m, false, |c| c["name"] != "editableFocus").active,
            Some(other)
        );
        assert_eq!(
            resolve(&rules, "o", m | Modifiers::SHIFT, false, |_| true).active,
            Some(sibling)
        );
        rules.pop();
        assert_eq!(
            resolve(&rules, "n", m, false, |c| c["name"] != "editableFocus").active,
            Some(new)
        );
    }
}
