//! Capability declarations for libraries.
//!
//! A library lists what it may touch in a `[capabilities]` table of its manifest:
//!
//! ```toml
//! [capabilities]
//! network = ["api.example.com"]   # hosts it contacts
//! files = ["read"]                # "read" and/or "write"
//! environment = ["HOME"]          # environment variables it reads
//! processes = ["git"]             # commands it runs
//! clock = true                    # reads the system clock
//! python = true                   # calls into Python
//! host = ["app.ui:notify"]        # host functions the embedding application provides
//! ```
//!
//! `guion check` compares the declaration with what static inspection finds in the library's own
//! modules: using something undeclared is an error, declaring something unused is a warning. The
//! lock records the declaration, and an update that widens it stops until it is approved. A project
//! may also keep an `[approved-capabilities.NAME]` table per package (the same shape); once the
//! table exists, installing or updating a package that asks for more than its entry is refused.

use std::collections::BTreeSet;

/// `namespace:function`: the namespace is parts of `[a-z][a-z0-9_]*` joined by `.`, the function
/// is one such part. The same rule the compiler applies to an `extern host` target.
fn host_function_name_is_valid(name: &str) -> bool {
    fn part(part: &str) -> bool {
        let mut chars = part.chars();
        chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    }
    name.split_once(':')
        .is_some_and(|(namespace, function)| namespace.split('.').all(part) && part(function))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub network: BTreeSet<String>,
    pub files: BTreeSet<String>,
    pub environment: BTreeSet<String>,
    pub processes: BTreeSet<String>,
    pub host: BTreeSet<String>,
    pub clock: bool,
    pub python: bool,
}

const KEYS: [&str; 7] = [
    "network",
    "files",
    "environment",
    "processes",
    "host",
    "clock",
    "python",
];

/// A TOML value as JSON. A date and time is the one-key object its own serialization uses.
pub fn toml_to_json(value: &guion_toml::Value) -> guion_json::Value {
    use guion_json::{Map, Number, Value};
    match value {
        guion_toml::Value::String(text) => Value::String(text.clone()),
        guion_toml::Value::Integer(number) => Value::Number(Number::from(*number)),
        guion_toml::Value::Float(number) => {
            Number::from_f64(*number).map_or(Value::Null, Value::Number)
        }
        guion_toml::Value::Boolean(flag) => Value::Bool(*flag),
        guion_toml::Value::Datetime(moment) => {
            let mut object = Map::new();
            object.insert(
                "$__toml_private_datetime".to_owned(),
                Value::String(moment.to_string()),
            );
            Value::Object(object)
        }
        guion_toml::Value::Array(items) => Value::Array(items.iter().map(toml_to_json).collect()),
        guion_toml::Value::Table(table) => {
            let mut object = Map::new();
            for (key, item) in table {
                object.insert(key.clone(), toml_to_json(item));
            }
            Value::Object(object)
        }
    }
}

/// The `network` entry that stands for every host.
pub const ANY_HOST: &str = "*";

impl Capabilities {
    pub fn is_empty(&self) -> bool {
        *self == Capabilities::default()
    }

    pub fn to_toml_json(&self) -> guion_json::Value {
        toml_to_json(&self.to_toml())
    }

    pub fn from_toml(value: Option<&guion_toml::Value>) -> Result<Capabilities, String> {
        let Some(value) = value else {
            return Ok(Capabilities::default());
        };
        let table = value.as_table().ok_or("[capabilities] must be a table")?;
        if let Some(unknown) = table.keys().find(|key| !KEYS.contains(&key.as_str())) {
            return Err(format!(
                "[capabilities] has an unknown entry `{unknown}`; known entries are {}",
                KEYS.join(", ")
            ));
        }
        let list = |key: &str| -> Result<BTreeSet<String>, String> {
            let Some(entry) = table.get(key) else {
                return Ok(BTreeSet::new());
            };
            let items = entry
                .as_array()
                .ok_or_else(|| format!("[capabilities].{key} must be a list of text"))?;
            items
                .iter()
                .map(|item| {
                    item.as_str()
                        .filter(|text| !text.is_empty())
                        .map(str::to_owned)
                        .ok_or_else(|| {
                            format!("[capabilities].{key} must contain only non-empty text")
                        })
                })
                .collect()
        };
        let flag = |key: &str| -> Result<bool, String> {
            match table.get(key) {
                None => Ok(false),
                Some(entry) => entry
                    .as_bool()
                    .ok_or_else(|| format!("[capabilities].{key} must be true or false")),
            }
        };
        let capabilities = Capabilities {
            network: list("network")?,
            files: list("files")?,
            environment: list("environment")?,
            processes: list("processes")?,
            host: list("host")?,
            clock: flag("clock")?,
            python: flag("python")?,
        };
        if let Some(bad) = capabilities
            .files
            .iter()
            .find(|mode| !matches!(mode.as_str(), "read" | "write"))
        {
            return Err(format!(
                "[capabilities].files entries must be \"read\" or \"write\", got `{bad}`"
            ));
        }
        if let Some(bad) = capabilities
            .host
            .iter()
            .find(|name| !host_function_name_is_valid(name))
        {
            return Err(format!(
                "[capabilities].host entries must look like \"namespace:function\" (lowercase letters, digits and `_`; the namespace may join parts with `.`), got `{bad}`"
            ));
        }
        Ok(capabilities)
    }

    pub fn to_toml(&self) -> guion_toml::Value {
        let mut table = guion_toml::map::Map::new();
        let list = |items: &BTreeSet<String>| {
            guion_toml::Value::Array(
                items
                    .iter()
                    .cloned()
                    .map(guion_toml::Value::String)
                    .collect(),
            )
        };
        if !self.network.is_empty() {
            table.insert("network".into(), list(&self.network));
        }
        if !self.files.is_empty() {
            table.insert("files".into(), list(&self.files));
        }
        if !self.environment.is_empty() {
            table.insert("environment".into(), list(&self.environment));
        }
        if !self.processes.is_empty() {
            table.insert("processes".into(), list(&self.processes));
        }
        if !self.host.is_empty() {
            table.insert("host".into(), list(&self.host));
        }
        if self.clock {
            table.insert("clock".into(), guion_toml::Value::Boolean(true));
        }
        if self.python {
            table.insert("python".into(), guion_toml::Value::Boolean(true));
        }
        guion_toml::Value::Table(table)
    }

    /// What `self` asks for beyond `approved`, one line per kind of access, in the form
    /// `network: +hosts ["api.example.com"]`. Empty when nothing is beyond it.
    pub fn delta_beyond(&self, approved: &Capabilities) -> Vec<String> {
        let mut lines = Vec::new();
        // `"*"` is the wildcard: an approval of "*" covers every host, and a request for "*" is
        // shown as "any host", not as a host named `*`.
        if !approved.network.contains(ANY_HOST) {
            let extra: Vec<String> = self
                .network
                .iter()
                .filter(|host| !approved.network.contains(*host))
                .map(|host| {
                    if host == ANY_HOST {
                        "any host".to_owned()
                    } else {
                        format!("{host:?}")
                    }
                })
                .collect();
            if !extra.is_empty() {
                lines.push(format!("network: +hosts [{}]", extra.join(", ")));
            }
        }
        let mut extend =
            |label: &str, noun: &str, now: &BTreeSet<String>, ok: &BTreeSet<String>| {
                let extra: Vec<String> =
                    now.difference(ok).map(|item| format!("{item:?}")).collect();
                if !extra.is_empty() {
                    lines.push(format!("{label}: +{noun} [{}]", extra.join(", ")));
                }
            };
        extend("files", "modes", &self.files, &approved.files);
        extend(
            "environment",
            "variables",
            &self.environment,
            &approved.environment,
        );
        extend(
            "processes",
            "commands",
            &self.processes,
            &approved.processes,
        );
        extend("host", "functions", &self.host, &approved.host);
        if self.clock && !approved.clock {
            lines.push("clock: +true".into());
        }
        if self.python && !approved.python {
            lines.push("python: +true".into());
        }
        lines
    }

    /// The effects in `used` that this declaration does not cover, each with the entry that would
    /// cover it, for example `filesystem.write (files = ["write"])`. Effects with no capability
    /// (output, concurrency) are never listed.
    pub fn uncovered_effects(&self, used: &BTreeSet<String>) -> Vec<String> {
        let network = !self.network.is_empty();
        let rows: [(&str, bool, &str); 8] = [
            (
                "filesystem.read",
                self.files.contains("read"),
                "files = [\"read\"]",
            ),
            (
                "filesystem.write",
                self.files.contains("write"),
                "files = [\"write\"]",
            ),
            ("network.http", network, "network = [\"host\"]"),
            ("network.socket", network, "network = [\"host\"]"),
            (
                "process.environment",
                !self.environment.is_empty(),
                "environment = [\"NAME\"]",
            ),
            (
                "process.spawn",
                !self.processes.is_empty(),
                "processes = [\"command\"]",
            ),
            ("clock.read", self.clock, "clock = true"),
            ("python.opaque", self.python, "python = true"),
        ];
        rows.iter()
            .filter(|(effect, covered, _)| used.contains(*effect) && !covered)
            .map(|(effect, _, entry)| format!("{effect} ({entry})"))
            .collect()
    }

    /// The host functions in `used` that this declaration does not list, each with the entry that
    /// would cover it, for example `host.call app:notify (host = ["app:notify"])`.
    pub fn uncovered_host_calls(&self, used: &BTreeSet<String>) -> Vec<String> {
        used.difference(&self.host)
            .map(|name| format!("host.call {name} (host = [{name:?}])"))
            .collect()
    }

    /// Compares the declared host functions with the ones the library's own modules reach.
    /// Returns `(errors, warnings)`: reaching one that is not declared is an error, declaring one
    /// nothing reaches is a warning.
    pub fn compare_with_host_calls(&self, used: &BTreeSet<String>) -> (Vec<String>, Vec<String>) {
        let errors = used
            .difference(&self.host)
            .map(|name| format!("the library calls the host function `{name}` but does not declare it; add `host = [\"{name}\"]` to [capabilities] in guion.toml"))
            .collect();
        let warnings = self
            .host
            .difference(used)
            .map(|name| format!("[capabilities] declares the host function `{name}` but the library never calls it"))
            .collect();
        (errors, warnings)
    }

    /// Compares a declaration with the effects static inspection found in the library's own
    /// modules. Returns `(errors, warnings)`.
    pub fn compare_with_effects(&self, used: &BTreeSet<String>) -> (Vec<String>, Vec<String>) {
        let mut errors = Vec::new();
        let mut warnings = Vec::new();
        let network_used = used.contains("network.http") || used.contains("network.socket");
        if network_used && self.network.is_empty() {
            errors.push("the library uses the network but declares no hosts; add `network = [\"host\"]` to [capabilities] in guion.toml".into());
        } else if !network_used && !self.network.is_empty() {
            warnings.push(
                "[capabilities] declares network hosts but the library never uses the network"
                    .into(),
            );
        }
        let mut require = |used_effect: &str, declared: bool, advice: &str| {
            if used.contains(used_effect) && !declared {
                errors.push(format!("the library uses `{used_effect}` but does not declare it; add {advice} to [capabilities] in guion.toml"));
            } else if !used.contains(used_effect) && declared {
                warnings.push(format!(
                    "[capabilities] declares {advice} but the library never uses `{used_effect}`"
                ));
            }
        };
        require(
            "filesystem.read",
            self.files.contains("read"),
            "`files = [\"read\"]`",
        );
        require(
            "filesystem.write",
            self.files.contains("write"),
            "`files = [\"write\"]`",
        );
        require(
            "process.environment",
            !self.environment.is_empty(),
            "`environment = [\"NAME\"]`",
        );
        require(
            "process.spawn",
            !self.processes.is_empty(),
            "`processes = [\"command\"]`",
        );
        require("clock.read", self.clock, "`clock = true`");
        require("python.opaque", self.python, "`python = true`");
        (errors, warnings)
    }
}

impl Capabilities {
    /// Compares declared network hosts with the hosts named by string literals in the library's
    /// code (URLs, and bare declared host names). An undeclared URL host is an error. Network use
    /// with no literal host at all is reported, because the declaration then cannot be confirmed
    /// from the code; so is each declared host that no literal names while others are named.
    pub fn compare_with_hosts(
        &self,
        used: &BTreeSet<String>,
        literal_hosts: &std::collections::BTreeMap<String, String>,
    ) -> (Vec<String>, Vec<String>) {
        let mut errors = Vec::new();
        let mut warnings = Vec::new();
        if !(used.contains("network.http") || used.contains("network.socket")) {
            return (errors, warnings);
        }
        let declared: BTreeSet<String> = self
            .network
            .iter()
            .map(|host| host.to_ascii_lowercase())
            .collect();
        // `"*"` lists every host: no literal host can be undeclared, and there is no narrower
        // declaration to confirm against the code.
        if declared.contains(ANY_HOST) {
            return (errors, warnings);
        }
        for (host, function) in literal_hosts {
            if !declared.contains(host) {
                errors.push(format!("`{function}` contacts `{host}`, which [capabilities] `network` does not list; add it to `network` in guion.toml"));
            }
        }
        if literal_hosts.is_empty() && !self.network.is_empty() {
            warnings.push("no host in [capabilities] `network` appears as a URL or host name in the library's code, so the declaration cannot be confirmed; reviewers should check where requests go".into());
        } else {
            for host in &declared {
                if !literal_hosts.contains_key(host) {
                    warnings.push(format!("`{host}` is declared in [capabilities] `network` but no URL or host name in the library's code names it, so the declaration cannot be confirmed for it"));
                }
            }
        }
        (errors, warnings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Capabilities {
        let value: guion_toml::Value = guion_toml::from_str(text).unwrap();
        Capabilities::from_toml(value.get("capabilities")).unwrap()
    }

    fn effects(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn declarations_round_trip_through_toml() {
        let declared =
            parse("[capabilities]\nnetwork = [\"a.example\"]\nfiles = [\"read\"]\nclock = true\n");
        assert!(declared.network.contains("a.example") && declared.clock);
        let again = Capabilities::from_toml(Some(&declared.to_toml())).unwrap();
        assert_eq!(declared, again);
        assert!(Capabilities::default().is_empty());
    }

    fn hosts(items: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
        items
            .iter()
            .map(|(host, function)| ((*host).to_owned(), (*function).to_owned()))
            .collect()
    }

    #[test]
    fn a_wildcard_network_declaration_covers_every_literal_host() {
        let used = effects(&["network.http"]);
        let literals = hosts(&[("www.w3.org", "ns"), ("example.com", "get")]);
        let (errors, warnings) =
            parse("[capabilities]\nnetwork = [\"*\"]\n").compare_with_hosts(&used, &literals);
        assert!(
            errors.is_empty() && warnings.is_empty(),
            "{errors:?} {warnings:?}"
        );
        let (errors, warnings) =
            parse("[capabilities]\nnetwork = [\"*\"]\n").compare_with_hosts(&used, &hosts(&[]));
        assert!(errors.is_empty() && warnings.is_empty());
    }

    #[test]
    fn without_a_wildcard_undeclared_hosts_are_still_errors() {
        let used = effects(&["network.http"]);
        let literals = hosts(&[("www.w3.org", "ns"), ("a.example", "get")]);
        let (errors, warnings) =
            parse("[capabilities]\nnetwork = [\"a.example\", \"b.example\"]\n")
                .compare_with_hosts(&used, &literals);
        assert_eq!(errors.len(), 1);
        assert!(
            errors[0].contains("`ns` contacts `www.w3.org`"),
            "{errors:?}"
        );
        assert!(warnings.iter().any(|w| w.contains("`b.example`")));
        let (errors, warnings) = parse("[capabilities]\nnetwork = [\"a.example\"]\n")
            .compare_with_hosts(&used, &hosts(&[]));
        assert!(errors.is_empty());
        assert!(warnings.iter().any(|w| w.contains("cannot be confirmed")));
    }

    #[test]
    fn a_wildcard_is_shown_as_any_host_and_an_approval_of_it_covers_all() {
        let wild = parse("[capabilities]\nnetwork = [\"*\"]\n");
        let none = parse("[capabilities]\nfiles = [\"read\"]\n");
        assert_eq!(
            wild.delta_beyond(&none),
            vec!["network: +hosts [any host]".to_owned()]
        );
        assert!(wild.delta_beyond(&wild).is_empty());
        let named = parse("[capabilities]\nnetwork = [\"a.example\"]\n");
        assert!(named.delta_beyond(&wild).is_empty());
        assert_eq!(
            wild.delta_beyond(&named),
            vec!["network: +hosts [any host]".to_owned()]
        );
    }

    #[test]
    fn bad_declarations_are_refused() {
        for text in [
            "[capabilities]\nnetwork = \"x\"\n",
            "[capabilities]\nfiles = [\"execute\"]\n",
            "[capabilities]\nbogus = true\n",
            "[capabilities]\nclock = \"yes\"\n",
        ] {
            let value: guion_toml::Value = guion_toml::from_str(text).unwrap();
            assert!(
                Capabilities::from_toml(value.get("capabilities")).is_err(),
                "{text}"
            );
        }
    }

    #[test]
    fn undeclared_use_is_an_error_and_unused_declarations_warn() {
        let declared = parse("[capabilities]\nfiles = [\"read\"]\nclock = true\n");
        let (errors, warnings) = declared.compare_with_effects(&effects(&[
            "filesystem.read",
            "network.http",
            "process.spawn",
        ]));
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("uses the network")));
        assert!(errors.iter().any(|e| e.contains("process.spawn")));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("clock"));
    }

    #[test]
    fn host_entries_are_validated_compared_and_widened() {
        let declared = parse("[capabilities]\nhost = [\"app.ui:notify\", \"app:unused\"]\n");
        assert_eq!(
            Capabilities::from_toml(Some(&declared.to_toml())).unwrap(),
            declared
        );
        for bad in ["notify", "App:notify", "app:", ":x", "a b:c"] {
            let text = format!("[capabilities]\nhost = [\"{bad}\"]\n");
            let value: guion_toml::Value = guion_toml::from_str(&text).unwrap();
            assert!(
                Capabilities::from_toml(value.get("capabilities")).is_err(),
                "{bad}"
            );
        }
        let (errors, warnings) =
            declared.compare_with_host_calls(&effects(&["app.ui:notify", "app:other"]));
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("app:other"));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("app:unused"));
        let wider =
            parse("[capabilities]\nhost = [\"app.ui:notify\", \"app:more\", \"app:unused\"]\n");
        assert_eq!(
            wider.delta_beyond(&declared),
            vec!["host: +functions [\"app:more\"]"]
        );
    }

    #[test]
    fn widening_is_reported_as_a_delta() {
        let before = parse("[capabilities]\nnetwork = [\"a.example\"]\n");
        let after = parse(
            "[capabilities]\nnetwork = [\"a.example\", \"b.example\"]\nprocesses = [\"git\"]\n",
        );
        let added = after.delta_beyond(&before);
        assert_eq!(
            added,
            vec![
                "network: +hosts [\"b.example\"]",
                "processes: +commands [\"git\"]"
            ]
        );
        assert!(before.delta_beyond(&after).is_empty());
    }
}
