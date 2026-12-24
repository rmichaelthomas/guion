//! What a program needs versus what it has: the `inspect --grants` report, which also drives the
//! question `guion run` asks before a run. See `docs/design-scoped-profiles.md`.
//!
//! Targets come from literals the compiled code can see. Where a target is computed (a host read
//! from a file, say) the report says so instead of guessing.

use guion_model::{Artifact, GrantHint, Op, Value};
use guion_runtime::{GrantKind, HostPolicy};
use std::collections::BTreeSet;

/// One thing the entry-reachable code may do that needs a grant.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Need {
    pub kind: NeedKind,
    /// The literal target, or `None` when it is only known while running.
    pub target: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NeedKind {
    Fetch,
    Run,
    Clock,
    Environment,
    Connect,
    Listen,
    /// A function the embedding application provides. The command line provides none, so this
    /// is reported but never granted or asked about.
    HostCall,
}

impl NeedKind {
    fn grant_kind(self) -> GrantKind {
        match self {
            NeedKind::HostCall => unreachable!("host calls have no grant kind"),
            NeedKind::Fetch => GrantKind::HttpHost,
            NeedKind::Run => GrantKind::Command,
            NeedKind::Clock => GrantKind::Clock,
            NeedKind::Environment => GrantKind::Environment,
            NeedKind::Connect => GrantKind::Connect,
            NeedKind::Listen => GrantKind::Bind,
        }
    }

    fn name(self) -> &'static str {
        if self == NeedKind::HostCall {
            return "host_function";
        }
        self.grant_kind().name()
    }
}

impl Need {
    /// Plain words, as shown in the report and in the question.
    pub fn phrase(&self) -> String {
        if self.kind == NeedKind::HostCall {
            return format!(
                "call the host function {}",
                self.target.as_deref().unwrap_or("?")
            );
        }
        match &self.target {
            Some(target) => self.kind.grant_kind().phrase(target),
            None => match self.kind {
                NeedKind::Fetch => "fetch from a host chosen while running".to_owned(),
                NeedKind::Run => "run a command chosen while running".to_owned(),
                NeedKind::Environment => {
                    "read an environment variable chosen while running".to_owned()
                }
                NeedKind::Connect => "connect to a host chosen while running".to_owned(),
                NeedKind::Listen => "listen on an address chosen while running".to_owned(),
                NeedKind::Clock => "read the clock".to_owned(),
                NeedKind::HostCall => unreachable!("handled above"),
            },
        }
    }

    /// The grant that would allow this need, when the target is known.
    pub fn hint(&self) -> Option<GrantHint> {
        let target = self.target.as_deref();
        if self.kind == NeedKind::HostCall {
            return None;
        }
        Some(match (self.kind, target) {
            (NeedKind::Clock, _) => GrantHint::clock(),
            (NeedKind::Fetch, Some(host)) => GrantHint::network_host(host),
            (NeedKind::Run, Some(name)) => GrantHint::command(name),
            (NeedKind::Environment, Some(name)) => GrantHint::environment_variable(name),
            (NeedKind::Connect, Some(entry)) => GrantHint::socket_connect(entry),
            (NeedKind::Listen, Some(entry)) => GrantHint::socket_bind(entry),
            _ => return None,
        })
    }

    pub fn is_granted(&self, policy: &HostPolicy) -> bool {
        if self.kind == NeedKind::HostCall {
            return self
                .target
                .as_deref()
                .is_some_and(|name| policy.allowed_host_functions.contains(name));
        }
        if self.kind == NeedKind::Clock {
            return policy.allow_clock;
        }
        let Some(target) = self.target.as_deref() else {
            return false;
        };
        match self.kind {
            NeedKind::HostCall => false,
            NeedKind::Clock => policy.allow_clock,
            NeedKind::Fetch => policy.allowed_http_hosts.contains(target),
            NeedKind::Run => policy.allowed_commands.contains(target),
            NeedKind::Environment => policy.allowed_environment_variables.contains(target),
            NeedKind::Connect => socket_granted(&policy.allowed_connect, target),
            NeedKind::Listen => socket_granted(&policy.allowed_bind, target),
        }
    }

    /// Allow this need for the rest of the run by adding it to the policy's fixed sets.
    pub fn grant_for_run(&self, policy: &mut HostPolicy) {
        let Some(target) = self.target.clone() else {
            if self.kind == NeedKind::Clock {
                policy.allow_clock = true;
            }
            return;
        };
        match self.kind {
            // The command line grants no host function; an embedding application does.
            NeedKind::HostCall => {}
            NeedKind::Clock => policy.allow_clock = true,
            NeedKind::Fetch => {
                policy.allowed_http_hosts.insert(target);
            }
            NeedKind::Run => {
                policy.allowed_commands.insert(target);
            }
            NeedKind::Environment => {
                policy.allowed_environment_variables.insert(target);
            }
            NeedKind::Connect => {
                policy.allowed_connect.insert(target);
            }
            NeedKind::Listen => {
                policy.allowed_bind.insert(target);
            }
        }
    }

    /// Note that a person allowed this need at the question before the run.
    pub fn note_answered(&self, policy: &HostPolicy, always: bool) {
        if self.kind == NeedKind::HostCall {
            return;
        }
        policy.note_answered_grant(
            self.kind.grant_kind(),
            self.target.as_deref().unwrap_or(""),
            always,
        );
    }

    pub fn is_computed(&self) -> bool {
        self.target.is_none() && self.kind != NeedKind::Clock
    }
}

fn socket_granted(grants: &std::collections::HashSet<String>, entry: &str) -> bool {
    grants.contains(entry)
        || entry
            .rsplit_once(':')
            .is_some_and(|(host, _)| grants.contains(&format!("{host}:*")))
}

/// The pushes and pops of the few instructions that build the arguments of a call.
fn stack_effect(op: &Op) -> Option<(usize, usize)> {
    match op {
        Op::Const(_) | Op::Constant(_) | Op::Load(_) => Some((0, 1)),
        Op::MakeList(count) => Some((*count, 1)),
        _ => None,
    }
}

/// The literal text of each argument of the call ending at `call` (integers as digits), `None` where an argument is
/// not a single text or integer constant. `None` overall when the argument code is too complex to read.
pub(crate) fn literal_arguments(
    code: &[guion_model::Instruction],
    call: usize,
    argc: usize,
) -> Option<Vec<Option<String>>> {
    let mut end = call;
    let mut result = vec![None; argc];
    for slot in (0..argc).rev() {
        let mut outstanding = 1usize;
        let mut start = end;
        while outstanding > 0 {
            start = start.checked_sub(1)?;
            let (pops, pushes) = stack_effect(&code[start].op)?;
            outstanding = outstanding + pops - pushes;
        }
        if end - start == 1 {
            match &code[start].op {
                Op::Const(Value::Text(text)) => result[slot] = Some(text.as_ref().to_owned()),
                Op::Const(Value::Int(number)) => result[slot] = Some(number.to_string()),
                Op::Constant(constant) => {
                    if let Value::Text(text) = &constant.value {
                        result[slot] = Some(text.as_ref().to_owned());
                    }
                }
                _ => {}
            }
        }
        end = start;
    }
    Some(result)
}

pub(crate) fn short_name(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// Every grant the entry-reachable code may need, deduplicated and ordered.
pub fn needs(artifact: &Artifact, inspected: &guion_json::Value) -> Vec<Need> {
    needs_by_function(artifact, inspected)
        .into_iter()
        .map(|(_, need)| need)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The grants each entry-reachable function may need, as (function index, need) pairs, ordered.
/// A fetch is attributed to every function that fetches, with every literal URL host the
/// reachable code holds (which function's URL reaches which fetch is the flow analysis's work).
pub fn needs_by_function(artifact: &Artifact, inspected: &guion_json::Value) -> Vec<(usize, Need)> {
    let mut found = BTreeSet::new();
    let mut literal_hosts = BTreeSet::new();
    let mut fetchers = Vec::new();
    for (function_index, function) in artifact.functions.iter().enumerate() {
        let entry = &inspected["functions"][function.name.as_str()];
        if entry["entry_reachable"] != true {
            continue;
        }
        let direct = |effect: &str| {
            entry["direct_effects"]
                .as_array()
                .is_some_and(|effects| effects.iter().any(|value| value == effect))
        };
        if direct("clock.read") {
            found.insert((
                function_index,
                Need {
                    kind: NeedKind::Clock,
                    target: None,
                },
            ));
        }
        if direct("network.http") {
            fetchers.push(function_index);
        }
        for (index, instruction) in function.code.iter().enumerate() {
            match &instruction.op {
                Op::Const(_) | Op::Constant(_) => {
                    instruction.op.each_literal_text(&mut |text| {
                        if ["http://", "https://"]
                            .iter()
                            .any(|scheme| text.starts_with(scheme))
                        {
                            if let Some(host) = guion_http::Url::parse(text).ok().and_then(|url| {
                                url.host_str()
                                    .map(|host| host.trim_end_matches('.').to_ascii_lowercase())
                            }) {
                                literal_hosts.insert(host);
                            }
                        }
                    });
                }
                Op::HostCall(external, _) => {
                    if let Some(external) = artifact.externals.get(*external) {
                        found.insert((
                            function_index,
                            Need {
                                kind: NeedKind::HostCall,
                                target: Some(format!("{}:{}", external.module, external.callable)),
                            },
                        ));
                    }
                }
                Op::Environment => {
                    let name = literal_arguments(&function.code, index, 1)
                        .and_then(|mut arguments| arguments.remove(0));
                    found.insert((
                        function_index,
                        Need {
                            kind: NeedKind::Environment,
                            target: name,
                        },
                    ));
                }
                Op::Call(target, argc) => {
                    let Some(callee) = artifact.functions.get(*target) else {
                        continue;
                    };
                    let arguments = literal_arguments(&function.code, index, *argc);
                    let argument = |position: usize| {
                        arguments
                            .as_ref()
                            .and_then(|arguments| arguments.get(position).cloned().flatten())
                    };
                    match short_name(&callee.name) {
                        "process_run" | "start_process" => {
                            found.insert((
                                function_index,
                                Need {
                                    kind: NeedKind::Run,
                                    target: argument(0),
                                },
                            ));
                        }
                        "tcp_connect" | "tls_connect" | "tls_connect_with_identity" => {
                            found.insert((
                                function_index,
                                socket_need(NeedKind::Connect, argument(0), argument(1)),
                            ));
                        }
                        "udp_send_to" => {
                            found.insert((
                                function_index,
                                socket_need(NeedKind::Connect, argument(1), argument(2)),
                            ));
                        }
                        "tcp_listen" | "udp_bind" | "http_server_listen" => {
                            found.insert((
                                function_index,
                                socket_need(NeedKind::Listen, argument(0), argument(1)),
                            ));
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
    for function_index in fetchers {
        if literal_hosts.is_empty() {
            found.insert((
                function_index,
                Need {
                    kind: NeedKind::Fetch,
                    target: None,
                },
            ));
        }
        for host in &literal_hosts {
            found.insert((
                function_index,
                Need {
                    kind: NeedKind::Fetch,
                    target: Some(host.clone()),
                },
            ));
        }
    }
    found.into_iter().collect()
}

fn socket_need(kind: NeedKind, host: Option<String>, port: Option<String>) -> Need {
    Need {
        kind,
        target: match (host, port) {
            (Some(host), Some(port)) => Some(format!("{host}:{port}")),
            _ => None,
        },
    }
}

/// The report as JSON: each need with whether the project grants it and the grant that would.
pub fn report_json(source: &str, needs: &[Need], policy: &HostPolicy) -> guion_json::Value {
    let entries = needs
        .iter()
        .map(|need| {
            let hint = need.hint();
            guion_json::json!({
                "effect": need.kind.name(),
                "description": need.phrase(),
                "target": need.target,
                "computed": need.is_computed(),
                "granted": need.is_granted(policy),
                "grant": hint.as_ref().map(crate::grant_json),
            })
        })
        .collect::<Vec<_>>();
    let missing = needs
        .iter()
        .filter(|need| !need.is_granted(policy))
        .filter_map(Need::hint)
        .map(|hint| crate::grant_json(&hint))
        .collect::<Vec<_>>();
    guion_json::json!({
        "schema_version": 1,
        "kind": "guion_grants_report",
        "source": source,
        "needs": entries,
        "missing": missing,
        "capability_claim": "static_bytecode_literals_not_sandbox",
    })
}

/// The report as the two-column text shown by `guion inspect --grants`.
pub fn report_text(needs: &[Need], policy: &HostPolicy) -> String {
    if needs.is_empty() {
        return "needs no grants: nothing it can reach needs clock, network, command, socket, environment or host function access\n"
            .to_owned();
    }
    let width = needs
        .iter()
        .map(|need| need.phrase().len())
        .max()
        .unwrap_or(0)
        .max(28);
    let mut text = format!("{:<w$}granted?\n", "needs", w = width + 2);
    for need in needs {
        let phrase = need.phrase();
        let status = if need.is_granted(policy) {
            match need.hint().and_then(|hint| hint.table) {
                Some(table) => format!("yes  (guion.toml [{table}])"),
                None => "yes".to_owned(),
            }
        } else if let Some(hint) = need.hint() {
            let how = hint
                .manifest_line()
                .map(|line| format!("→ {line}"))
                .unwrap_or_else(|| format!("→ {}", hint.flag));
            format!("no   {how}")
        } else if need.kind == NeedKind::HostCall {
            "no   → provided and granted by the application that runs the program".to_owned()
        } else {
            "no   → known only while running".to_owned()
        };
        text.push_str(&format!("  {phrase:<width$}  {status}\n"));
    }
    text
}
