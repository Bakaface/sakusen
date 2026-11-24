//! The `notifications:` override block of a workflow or routine and its
//! `notify_if` condition. Both decode strictly although their parent entries
//! tolerate unknown keys.

use domain::text::quote;
use serde::de::{self, Deserialize, Deserializer, MapAccess, Visitor};
use serde::Serialize;
use std::fmt;

const OVERRIDE_KEYS: [&str; 4] = ["on_complete", "on_failed", "on_waiting_input", "notify_if"];
const CONDITION_KEYS: [&str; 3] = ["step_context_nonempty", "step_context_contains", "marker"];

/// Per-event switches that override the global ones only when set.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct NotificationOverrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_complete: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_failed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_waiting_input: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notify_if: Option<NotifyCondition>,
}

/// Limits completion notifications to runs where a step's context is
/// non-blank or contains a marker.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct NotifyCondition {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub step_context_nonempty: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub step_context_contains: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub marker: String,
}

fn unknown(scope: &str, key: &str, known: &[&str]) -> String {
    format!("{scope}: unknown field {} (valid: {})", quote(key), known.join(", "))
}

impl<'de> Deserialize<'de> for NotificationOverrides {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = NotificationOverrides;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a notifications mapping")
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(NotificationOverrides::default())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = NotificationOverrides::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "on_complete" => out.on_complete = map.next_value()?,
                        "on_failed" => out.on_failed = map.next_value()?,
                        "on_waiting_input" => out.on_waiting_input = map.next_value()?,
                        "notify_if" => out.notify_if = map.next_value()?,
                        _ => return Err(de::Error::custom(unknown("notifications", &key, &OVERRIDE_KEYS))),
                    }
                }
                Ok(out)
            }
        }
        d.deserialize_any(V)
    }
}

impl<'de> Deserialize<'de> for NotifyCondition {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = NotifyCondition;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a notify_if mapping")
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(NotifyCondition::default())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = NotifyCondition::default();
                while let Some(key) = map.next_key::<String>()? {
                    let value: Option<String> = match key.as_str() {
                        "step_context_nonempty" | "step_context_contains" | "marker" => map.next_value()?,
                        _ => return Err(de::Error::custom(unknown("notify_if", &key, &CONDITION_KEYS))),
                    };
                    let value = value.unwrap_or_default();
                    match key.as_str() {
                        "step_context_nonempty" => out.step_context_nonempty = value,
                        "step_context_contains" => out.step_context_contains = value,
                        _ => out.marker = value,
                    }
                }
                Ok(out)
            }
        }
        d.deserialize_any(V)
    }
}

impl NotifyCondition {
    /// The step whose context the condition inspects.
    pub fn step(&self) -> &str {
        if self.step_context_contains.is_empty() { &self.step_context_nonempty } else { &self.step_context_contains }
    }

    /// Whether `context` satisfies the condition.
    pub fn matches(&self, context: &str) -> bool {
        if self.step_context_contains.is_empty() {
            !context.trim().is_empty()
        } else {
            context.contains(&self.marker)
        }
    }
}

/// The switches one task's events use after the cascade: each field comes from
/// the routine, then the workflow, then the global block; `notify_if` comes
/// whole from the most specific tier that sets it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Effective {
    pub enabled: bool,
    pub on_complete: bool,
    pub on_failed: bool,
    pub on_waiting_input: bool,
    pub notify_if: Option<NotifyCondition>,
    /// Whether a routine or workflow tier set `on_complete` or `on_failed`: an
    /// event an override turned off also skips the all-tasks-completed check.
    pub on_complete_set: bool,
    pub on_failed_set: bool,
}

impl Effective {
    /// Resolves `global` under the optional `workflow` and `routine` tiers.
    pub fn resolve(
        global: &crate::file::NotificationsBlock,
        workflow: Option<&NotificationOverrides>,
        routine: Option<&NotificationOverrides>,
    ) -> Effective {
        let tiers = [routine, workflow];
        let pick = |field: fn(&NotificationOverrides) -> Option<bool>, base: bool| {
            tiers.iter().flatten().find_map(|t| field(t)).unwrap_or(base)
        };
        Effective {
            enabled: global.enabled,
            on_complete: pick(|t| t.on_complete, global.on_complete),
            on_failed: pick(|t| t.on_failed, global.on_failed),
            on_waiting_input: pick(|t| t.on_waiting_input, global.on_waiting_input),
            notify_if: tiers.iter().flatten().find_map(|t| t.notify_if.clone()),
            on_complete_set: tiers.iter().flatten().any(|t| t.on_complete.is_some()),
            on_failed_set: tiers.iter().flatten().any(|t| t.on_failed.is_some()),
        }
    }
}

impl NotificationOverrides {
    /// The first problem with `notify_if`, given the bound workflow's step,
    /// branch and node names.
    pub fn issue(&self, step_names: &[String]) -> Option<String> {
        let c = self.notify_if.as_ref()?;
        const P: &str = "notifications.notify_if";
        let (nonempty, contains) = (!c.step_context_nonempty.is_empty(), !c.step_context_contains.is_empty());
        if nonempty && contains {
            return Some(format!("{P}: set exactly one of `step_context_nonempty` or `step_context_contains`, not both"));
        }
        if !nonempty && !contains {
            return Some(format!("{P}: set one of `step_context_nonempty` or `step_context_contains`"));
        }
        if contains && c.marker.trim().is_empty() {
            return Some(format!("{P}: `marker` is required with `step_context_contains`"));
        }
        if nonempty && !c.marker.is_empty() {
            return Some(format!("{P}: `marker` is only valid with `step_context_contains`"));
        }
        let step = c.step();
        (!step_names.iter().any(|n| n == step)).then(|| format!("{P}: step {} does not exist", quote(step)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cond(nonempty: &str, contains: &str, marker: &str) -> NotificationOverrides {
        NotificationOverrides {
            notify_if: Some(NotifyCondition {
                step_context_nonempty: nonempty.into(),
                step_context_contains: contains.into(),
                marker: marker.into(),
            }),
            ..NotificationOverrides::default()
        }
    }

    #[test]
    fn notify_if_issues() {
        let names = vec!["a".to_owned()];
        assert_eq!(cond("a", "", "").issue(&names), None);
        assert_eq!(cond("", "a", "ok").issue(&names), None);
        assert!(cond("a", "a", "").issue(&names).is_some_and(|e| e.contains("not both")));
        assert!(cond("", "a", " ").issue(&names).is_some_and(|e| e.contains("is required")));
        assert!(cond("a", "", "m").issue(&names).is_some_and(|e| e.contains("only valid")));
        assert_eq!(
            cond("b", "", "").issue(&names),
            Some("notifications.notify_if: step \"b\" does not exist".to_owned())
        );
        assert_eq!(NotificationOverrides::default().issue(&names), None);
    }

    #[test]
    fn cascade_per_field() {
        let global = crate::file::NotificationsBlock {
            enabled: true,
            on_complete: true,
            on_failed: false,
            ..crate::file::NotificationsBlock::default()
        };
        let wf = NotificationOverrides { on_complete: Some(false), on_failed: Some(true), ..cond("a", "", "") };
        let routine = NotificationOverrides { on_complete: Some(true), ..NotificationOverrides::default() };
        let e = Effective::resolve(&global, Some(&wf), Some(&routine));
        assert!(e.enabled && e.on_complete && e.on_failed && !e.on_waiting_input);
        assert_eq!(e.notify_if.map(|c| c.step_context_nonempty), Some("a".to_owned()));
        assert!(!Effective::resolve(&global, Some(&wf), None).on_complete);
        assert!(Effective::resolve(&global, None, None).on_complete);
        assert!(e.on_complete_set && e.on_failed_set);
        assert!(!Effective::resolve(&global, None, Some(&routine)).on_failed_set);
    }

    #[test]
    fn matches() {
        let c = NotifyCondition { step_context_contains: "s".into(), marker: "OK".into(), ..NotifyCondition::default() };
        assert!(c.matches("all OK"));
        assert!(!c.matches("ok"));
        let n = NotifyCondition { step_context_nonempty: "s".into(), ..NotifyCondition::default() };
        assert!(!n.matches("  \n"));
    }
}
