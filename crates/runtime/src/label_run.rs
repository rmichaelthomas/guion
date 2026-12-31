//! The gate of data terms: before an effect happens, whether the terms let the data it was given
//! go there. `guion_vm_core::labels` follows the labels and holds the rules; this decides which
//! place an effect really goes to, stops the run when it is refused, and keeps labelled data out
//! of what the run says about itself.

use super::*;
use guion_vm_core::labels::{
    effect_targets, handle_in, label_denied, op_effects, place_host, EffectTarget, FrameLabels,
    LabelRule, LabelState, Verdict, NO_LABELS,
};

/// Where one effect goes, as the rules are asked about it.
struct Place {
    text: String,
    /// The place was worked out from labelled data, so it is not named in any message.
    labelled: bool,
}

/// The state a new instance follows labels with, when its policy has terms.
pub(super) fn label_state(
    artifact: &Artifact,
    policy: &HostPolicy,
) -> Result<Option<Box<LabelState>>, RuntimeError> {
    policy
        .terms
        .as_ref()
        .map(|rules| {
            let plan = LabelPlan::new(artifact, Arc::clone(rules))?;
            Ok(Box::new(LabelState::new(Arc::new(plan))))
        })
        .transpose()
}

/// The state of an instance forked from one that was loaded with the same terms.
pub(super) fn forked_label_state(
    artifact: &Artifact,
    policy: &HostPolicy,
    prototype: Option<&LabelState>,
) -> Result<Option<Box<LabelState>>, RuntimeError> {
    match (&policy.terms, prototype) {
        (Some(rules), Some(known)) if Arc::ptr_eq(rules, &known.plan().rules) => Ok(Some(
            Box::new(LabelState::new(Arc::new(known.plan().fresh()))),
        )),
        _ => label_state(artifact, policy),
    }
}

impl Instance {
    /// Whether the terms refuse what the instruction about to run was given at the place it goes
    /// to. A refusal is recorded, stops every task and worker of the run, and is the run's error.
    pub(super) fn check_labels(
        &mut self,
        frame: &FrameLabels,
        instruction: &guion_model::Instruction,
        stack: &[Value],
    ) -> Result<(), RuntimeError> {
        let Some(mut state) = self.labels.take() else {
            return Ok(());
        };
        let checked = self.checked_effect(&mut state, frame, instruction, stack);
        if let Err(error) = &checked {
            self.policy.record_denial(&error.code, &error.message, None);
            state.plan().refuse(error);
        }
        self.labels = Some(state);
        checked
    }

    fn checked_effect(
        &mut self,
        state: &mut LabelState,
        frame: &FrameLabels,
        instruction: &guion_model::Instruction,
        stack: &[Value],
    ) -> Result<(), RuntimeError> {
        self.policy.quiet = false;
        if let Some(error) = state.plan().refusal() {
            return Err(error);
        }
        let op = &instruction.op;
        let set = state.handed_on();
        let labels = state.plan().labels(set);
        let operands = state.operands(stack);
        let rules = Arc::clone(&state.plan().rules);
        let mut opened = None;
        for kind in op_effects(op) {
            for target in effect_targets(op, kind) {
                let place = self.place(state, frame, op, operands, target);
                let mut covers = |rule: &LabelRule| {
                    place
                        .as_ref()
                        .is_some_and(|place| self.rule_covers(rule, kind, &place.text))
                };
                let mut refused = None;
                if labels.is_empty() {
                    match rules.decide(None, kind, &mut covers) {
                        Verdict::Allowed => {}
                        verdict => refused = Some((None, verdict)),
                    }
                }
                for (label, origins) in &labels {
                    match rules.decide(Some(label), kind, &mut covers) {
                        Verdict::Allowed => {}
                        verdict => {
                            refused = Some((Some((&**label, origins)), verdict));
                            break;
                        }
                    }
                }
                if let Some((label, verdict)) = refused {
                    // A URL is named without the keys it carries.
                    let shown = place
                        .as_ref()
                        .map(|place| guion_http::secrets::redact_urls(&place.text));
                    let named = match &place {
                        Some(place) if place.labelled => None,
                        _ => Some(shown.as_deref().unwrap_or_default()),
                    };
                    return Err(label_denied(
                        label,
                        kind,
                        named,
                        verdict,
                        &self.artifact,
                        instruction.span,
                    ));
                }
                if let Some(place) = place {
                    // What asks a person for a grant, and what a run reports of its effects, name
                    // the place: not when it was worked out from data that may not be shown.
                    self.policy.quiet |= place.labelled && state.keeps_from_stderr(set);
                    opened = Some(place.text);
                }
            }
        }
        state.opening = opened;
        Ok(())
    }

    /// The place an effect goes to, or `None` for a kind that has none.
    fn place(
        &self,
        state: &LabelState,
        frame: &FrameLabels,
        op: &Op,
        operands: &[Value],
        target: EffectTarget,
    ) -> Option<Place> {
        let (index, text) = match target {
            EffectTarget::Nothing => return None,
            EffectTarget::External(index) => {
                return self.artifact.externals.get(index).map(|external| Place {
                    text: format!("{}:{}", external.module, external.callable),
                    labelled: false,
                })
            }
            EffectTarget::Operand(index) => (
                index,
                match operands.get(index) {
                    Some(Value::Text(text)) => text.to_string(),
                    // Several names at once (`environment` of a list): never one place a rule names.
                    _ => String::new(),
                },
            ),
            EffectTarget::Handle(index) => (
                index,
                operands
                    .get(index)
                    .and_then(|value| handle_in(op, value, state.instance()))
                    .and_then(|handle| state.plan().opened_on(&handle))
                    .unwrap_or_default(),
            ),
        };
        Some(Place {
            text,
            labelled: state.operand_labels(frame, index) != NO_LABELS,
        })
    }

    fn rule_covers(&self, rule: &LabelRule, kind: &str, target: &str) -> bool {
        if kind.starts_with("filesystem.") {
            return rule.path == target
                || self.same_file(&rule.path, target, kind == "filesystem.write");
        }
        if kind == "network.http" {
            // The host the client will connect to, not what the text looks like.
            return match guion_http::Url::parse(target) {
                Ok(url) => url
                    .host_str()
                    .is_some_and(|host| place_host(host) == rule.host),
                Err(_) => false,
            };
        }
        rule.covers(target)
    }

    /// Whether two paths, as the program and the terms write them, are one file of the run.
    fn same_file(&self, left: &str, right: &str, write: bool) -> bool {
        let quiet = HostPolicy {
            allow_file_read: true,
            allow_file_write: true,
            broker: None,
            denials: Default::default(),
            ..self.policy.clone()
        };
        let resolve = |text: &str| -> Option<PathBuf> {
            let path = Path::new(text);
            if path.is_absolute() {
                return path.canonicalize().ok();
            }
            host_file_path(&quiet, text, write, Span::default())
                .ok()
                .map(|path| path.canonicalize().unwrap_or(path))
        };
        match (resolve(left), resolve(right)) {
            (Some(left), Some(right)) => left == right,
            _ => lexical(left) == lexical(right),
        }
    }

    /// Remember what the instruction that just ran opened, by the handle it gave back.
    pub(super) fn note_label_opened(&mut self, op: &Op, stack: &[Value]) {
        let Some(state) = self.labels.as_deref_mut() else {
            return;
        };
        let Some(target) = state.opening.take() else {
            return;
        };
        if let Some(handle) = stack
            .last()
            .and_then(|value| handle_in(op, value, state.instance()))
        {
            state.plan().note_opened(handle, target);
        }
    }

    /// The outcome of a run under terms, as it leaves the instance: a refusal anywhere in it is
    /// its error, and the text of any other error is kept from where it may not go.
    pub(super) fn label_outcome(
        &mut self,
        result: Result<Value, RuntimeError>,
    ) -> Result<Value, RuntimeError> {
        self.policy.quiet = false;
        let Some(state) = self.labels.as_deref_mut() else {
            return result;
        };
        let refusal = state.plan().refusal();
        let mut error = match (result, refusal) {
            (Err(error), _) if error.code == "R_LABEL_DENIED" => return Err(error),
            (_, Some(refusal)) => return Err(refusal),
            (Ok(value), None) => return Ok(value),
            (Err(error), None) => error,
        };
        if let Some(denial) = state.error_ends_the_run(&mut error) {
            error.grant = None;
            self.policy.record_denial("R_LABEL_DENIED", &denial, None);
        }
        Err(error)
    }
}

/// A path without its `.` parts and doubled slashes.
fn lexical(path: &str) -> PathBuf {
    Path::new(path)
        .components()
        .filter(|part| !matches!(part, std::path::Component::CurDir))
        .collect()
}
