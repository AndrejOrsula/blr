//! Private mutation-plan support for multi-step Blender operations.
//!
//! A mutation is deliberately represented as a short, local plan rather than a public
//! transaction abstraction.  The runner owns only the rollback actions that have been registered
//! after successful mutation steps; callers keep the domain-specific plan and its Blender handles.

use crate::{error::BlError, result::Result};

type RollbackAction<'a> = Box<dyn FnOnce() -> Result<()> + 'a>;

/// Fallible rollback runner used by bounded domain mutation plans.
pub(crate) struct RollbackRunner<'a> {
    operation: &'static str,
    completed_steps: usize,
    irreversible_steps: usize,
    rollback_actions: Vec<RollbackAction<'a>>,
}

impl<'a> RollbackRunner<'a> {
    pub(crate) fn new(operation: &'static str) -> Self {
        Self {
            operation,
            completed_steps: 0,
            irreversible_steps: 0,
            rollback_actions: Vec::new(),
        }
    }

    /// Applies one reversible step.  The caller must register its inverse only after this returns
    /// `Ok`, which makes an inverse impossible to run for a mutation that did not commit.
    #[cfg(test)]
    pub(crate) fn step<T>(&mut self, apply: impl FnOnce() -> Result<T>) -> Result<T> {
        let value = apply()?;
        self.completed_steps += 1;
        Ok(value)
    }

    /// Applies work for which Blender cannot promise that an error means "nothing changed".
    /// Successful work is still counted as a completed step; a failed attempt is surfaced as a
    /// partial mutation before the already-registered reversible work is rolled back.
    pub(crate) fn non_restorable_step<T>(
        &mut self,
        apply: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        match apply() {
            Ok(value) => {
                self.completed_steps += 1;
                Ok(value)
            }
            Err(source) => Err(BlError::PartialMutation {
                operation: self.operation,
                // The failing step may have mutated Blender before returning an error, but it is
                // not known to have committed. Report only the preceding confirmed steps.
                completed_steps: self.completed_steps,
                source: Box::new(source),
            }),
        }
    }

    /// Applies a mutation for which no inverse is available. A failure from this call is
    /// immediately partial; if it succeeds and a later step fails, the later primary error is
    /// wrapped as partial before ordinary rollback actions run.
    pub(crate) fn irreversible_step<T>(&mut self, apply: impl FnOnce() -> Result<T>) -> Result<T> {
        let value = self.non_restorable_step(apply)?;
        self.irreversible_steps += 1;
        Ok(value)
    }

    /// Registers an inverse or exact snapshot restore. A restore may be registered before an
    /// uncertain descriptor call when it is safe and idempotent against the pre-call state.
    pub(crate) fn register_rollback(&mut self, rollback: impl FnOnce() -> Result<()> + 'a) {
        self.rollback_actions.push(Box::new(rollback));
    }

    fn rollback(mut self, primary: BlError) -> BlError {
        let primary =
            if self.irreversible_steps > 0 && !matches!(primary, BlError::PartialMutation { .. }) {
                BlError::PartialMutation {
                    operation: self.operation,
                    completed_steps: self.completed_steps,
                    source: Box::new(primary),
                }
            } else {
                primary
            };
        // Structured primary/rollback diagnostics: the runner is the only seam that knows the
        // plan shape, so it reports the primary error and per-action rollback failures here.
        // The combined error below still carries every diagnostic for the caller; warn level is
        // reserved for the rollback-action failures this seam owns.
        tracing::debug!(
            operation = self.operation,
            completed_steps = self.completed_steps,
            irreversible_steps = self.irreversible_steps,
            rollback_action_count = self.rollback_actions.len(),
            primary_category = primary.tracing_category(),
            "mutation rollback started"
        );
        let mut cleanup_errors = Vec::new();
        // Index in rollback execution order (actions run in reverse registration order).
        let mut rollback_action_index = 0_usize;
        while let Some(rollback) = self.rollback_actions.pop() {
            if let Err(error) = rollback() {
                tracing::warn!(
                    operation = self.operation,
                    rollback_action_index,
                    cleanup_category = error.tracing_category(),
                    "rollback action failed"
                );
                cleanup_errors.push(error);
            }
            rollback_action_index += 1;
        }
        tracing::debug!(
            operation = self.operation,
            failed_rollback_count = cleanup_errors.len(),
            "mutation rollback completed"
        );

        match combine_diagnostics(cleanup_errors) {
            Some(cleanup) => BlError::PrimaryAndCleanup {
                primary: Box::new(primary),
                cleanup: Box::new(cleanup),
            },
            None => primary,
        }
    }
}

/// Runs a domain-specific mutation plan and rolls back every committed step when the plan fails.
pub(crate) fn run<'a, T, F>(operation: &'static str, plan: F) -> Result<T>
where
    F: FnOnce(&mut RollbackRunner<'a>) -> Result<T>,
{
    let mut runner = RollbackRunner::new(operation);
    match plan(&mut runner) {
        Ok(value) => Ok(value),
        Err(primary) => Err(runner.rollback(primary)),
    }
}

/// Retains every diagnostic in execution order by nesting the existing binary error shape.
fn combine_diagnostics(errors: Vec<BlError>) -> Option<BlError> {
    errors
        .into_iter()
        .reduce(|primary, cleanup| BlError::PrimaryAndCleanup {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Debug, Default, PartialEq, Eq)]
    struct RecordingGraph {
        nodes: Vec<&'static str>,
        sockets: Vec<&'static str>,
        links: Vec<(&'static str, &'static str)>,
        attempts: Vec<&'static str>,
        rollback_order: Vec<&'static str>,
        fail_step: Option<usize>,
        step_attempts: usize,
        fail_rollbacks: Vec<&'static str>,
    }

    impl RecordingGraph {
        fn apply_node(&mut self, node: &'static str) -> Result<()> {
            self.attempts.push(node);
            let attempt = self.step_attempts;
            self.step_attempts += 1;
            if self.fail_step == Some(attempt) {
                return Err(BlError::ValueError(format!("step {node} failed")));
            }
            self.nodes.push(node);
            Ok(())
        }

        fn apply_socket(&mut self, socket: &'static str) -> Result<()> {
            self.attempts.push(socket);
            let attempt = self.step_attempts;
            self.step_attempts += 1;
            if self.fail_step == Some(attempt) {
                return Err(BlError::ValueError(format!("step {socket} failed")));
            }
            self.sockets.push(socket);
            Ok(())
        }

        fn apply_pair(&mut self) -> Result<()> {
            self.attempts.push("pair");
            let attempt = self.step_attempts;
            self.step_attempts += 1;
            if self.fail_step == Some(attempt) {
                return Err(BlError::ValueError("step pair failed".to_owned()));
            }
            self.links.push(("input", "output"));
            Ok(())
        }

        fn rollback_node(&mut self, node: &'static str) -> Result<()> {
            self.rollback_order.push(node);
            if self.fail_rollbacks.contains(&node) {
                return Err(BlError::ValueError(format!("rollback {node} failed")));
            }
            self.nodes.retain(|current| *current != node);
            self.links
                .retain(|(input, output)| *input != node && *output != node);
            Ok(())
        }

        fn rollback_socket(&mut self, socket: &'static str) -> Result<()> {
            self.rollback_order.push(socket);
            if self.fail_rollbacks.contains(&socket) {
                return Err(BlError::ValueError(format!("rollback {socket} failed")));
            }
            self.sockets.retain(|current| *current != socket);
            Ok(())
        }
    }

    fn recording_interface(
        fail_step: Option<usize>,
        fail_rollbacks: &[&'static str],
    ) -> Result<()> {
        let graph = Rc::new(RefCell::new(RecordingGraph {
            fail_step,
            fail_rollbacks: fail_rollbacks.to_vec(),
            ..RecordingGraph::default()
        }));

        run("recording interface", |runner| {
            runner.non_restorable_step(|| graph.borrow_mut().apply_socket("input"))?;
            let graph_for_rollback = Rc::clone(&graph);
            runner.register_rollback(move || {
                graph_for_rollback.borrow_mut().rollback_socket("input")
            });

            runner.non_restorable_step(|| graph.borrow_mut().apply_socket("output"))?;
            let graph_for_rollback = Rc::clone(&graph);
            runner.register_rollback(move || {
                graph_for_rollback.borrow_mut().rollback_socket("output")
            });
            Ok(())
        })?;

        assert_eq!(graph.borrow().sockets, ["input", "output"]);
        assert_eq!(graph.borrow().rollback_order, [] as [&str; 0]);
        Ok(())
    }

    fn recording_zone(fail_step: Option<usize>, fail_rollbacks: &[&'static str]) -> Result<()> {
        let graph = Rc::new(RefCell::new(RecordingGraph {
            fail_step,
            fail_rollbacks: fail_rollbacks.to_vec(),
            ..RecordingGraph::default()
        }));

        run("recording zone", |runner| {
            runner.non_restorable_step(|| graph.borrow_mut().apply_node("input"))?;
            let graph_for_rollback = Rc::clone(&graph);
            runner
                .register_rollback(move || graph_for_rollback.borrow_mut().rollback_node("input"));

            runner.non_restorable_step(|| graph.borrow_mut().apply_node("output"))?;
            let graph_for_rollback = Rc::clone(&graph);
            runner
                .register_rollback(move || graph_for_rollback.borrow_mut().rollback_node("output"));

            runner.non_restorable_step(|| graph.borrow_mut().apply_pair())?;
            Ok(())
        })?;

        assert_eq!(graph.borrow().nodes, ["input", "output"]);
        assert_eq!(graph.borrow().links, [("input", "output")]);
        assert_eq!(graph.borrow().rollback_order, [] as [&str; 0]);
        Ok(())
    }

    fn diagnostic_messages(error: &BlError, messages: &mut Vec<String>) {
        match error {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                diagnostic_messages(primary, messages);
                diagnostic_messages(cleanup, messages);
            }
            other => messages.push(other.to_string()),
        }
    }

    #[test]
    fn recording_interface_rolls_back_each_step_and_reverses_order() {
        for fail_step in 0..2 {
            let graph = Rc::new(RefCell::new(RecordingGraph {
                fail_step: Some(fail_step),
                ..RecordingGraph::default()
            }));
            let result = run("recording interface", |runner| {
                runner.non_restorable_step(|| graph.borrow_mut().apply_socket("input"))?;
                let graph_for_rollback = Rc::clone(&graph);
                runner.register_rollback(move || {
                    graph_for_rollback.borrow_mut().rollback_socket("input")
                });
                runner.non_restorable_step(|| graph.borrow_mut().apply_socket("output"))?;
                let graph_for_rollback = Rc::clone(&graph);
                runner.register_rollback(move || {
                    graph_for_rollback.borrow_mut().rollback_socket("output")
                });
                Ok(())
            });

            assert!(result.is_err(), "failure at step {fail_step} must fail");
            let graph = graph.borrow();
            assert!(graph.sockets.is_empty(), "step {fail_step} left sockets");
            let expected = match fail_step {
                0 => vec![],
                1 => vec!["input"],
                _ => vec!["output", "input"],
            };
            assert_eq!(
                graph.rollback_order, expected,
                "failure at step {fail_step}"
            );
        }
    }

    #[test]
    fn recording_zone_rolls_back_each_step_and_reverses_order() {
        for fail_step in 0..=3 {
            let graph = Rc::new(RefCell::new(RecordingGraph {
                fail_step: Some(fail_step),
                ..RecordingGraph::default()
            }));
            let result = run("recording zone", |runner| {
                runner.non_restorable_step(|| graph.borrow_mut().apply_node("input"))?;
                let graph_for_rollback = Rc::clone(&graph);
                runner.register_rollback(move || {
                    graph_for_rollback.borrow_mut().rollback_node("input")
                });
                runner.non_restorable_step(|| graph.borrow_mut().apply_node("output"))?;
                let graph_for_rollback = Rc::clone(&graph);
                runner.register_rollback(move || {
                    graph_for_rollback.borrow_mut().rollback_node("output")
                });
                runner.non_restorable_step(|| graph.borrow_mut().apply_pair())?;
                Ok(())
            });

            if fail_step < 3 {
                assert!(result.is_err(), "failure at step {fail_step} must fail");
            } else {
                assert!(result.is_ok(), "the success path must commit every step");
            }
            let graph = graph.borrow();
            if fail_step < 3 {
                assert!(graph.nodes.is_empty(), "step {fail_step} left nodes");
                assert!(graph.links.is_empty(), "step {fail_step} left links");
            } else {
                assert_eq!(graph.nodes, ["input", "output"]);
                assert_eq!(graph.links, [("input", "output")]);
            }
            let expected_order = match fail_step {
                0 => vec![],
                1 => vec!["input"],
                2 => vec!["output", "input"],
                _ => vec![],
            };
            assert_eq!(
                graph.rollback_order, expected_order,
                "failure at step {fail_step}"
            );
        }
    }

    #[test]
    fn rollback_preserves_primary_and_every_cleanup_error() {
        let graph = Rc::new(RefCell::new(RecordingGraph {
            fail_step: Some(2),
            fail_rollbacks: vec!["input", "output"],
            ..RecordingGraph::default()
        }));
        let error = run("recording zone", |runner| {
            runner.non_restorable_step(|| graph.borrow_mut().apply_node("input"))?;
            let graph_for_rollback = Rc::clone(&graph);
            runner
                .register_rollback(move || graph_for_rollback.borrow_mut().rollback_node("input"));
            runner.non_restorable_step(|| graph.borrow_mut().apply_node("output"))?;
            let graph_for_rollback = Rc::clone(&graph);
            runner
                .register_rollback(move || graph_for_rollback.borrow_mut().rollback_node("output"));
            runner.non_restorable_step(|| graph.borrow_mut().apply_pair())?;
            Ok(())
        })
        .expect_err("pair failure must be returned");

        let mut messages = Vec::new();
        diagnostic_messages(&error, &mut messages);
        assert_eq!(messages.len(), 3);
        assert!(messages[0].contains("step pair failed"));
        assert!(messages[1].contains("rollback output failed"));
        assert!(messages[2].contains("rollback input failed"));
        assert_eq!(
            graph.borrow().rollback_order,
            ["output", "input"],
            "all rollback attempts run in reverse order"
        );
        assert_eq!(graph.borrow().nodes, ["input", "output"]);
    }

    #[test]
    fn non_restorable_failure_is_explicitly_partial() {
        let error = run("recording zone", |runner| {
            runner.non_restorable_step(|| {
                Err::<(), _>(BlError::ValueError(
                    "unknown Blender mutation state".to_owned(),
                ))
            })
        })
        .expect_err("non-restorable failure must fail");

        assert!(matches!(
            error,
            BlError::PartialMutation {
                operation: "recording zone",
                completed_steps: 0,
                ..
            }
        ));
    }

    #[test]
    fn successful_recording_plans_have_no_rollback_activity() {
        recording_interface(None, &[]).unwrap();
        recording_zone(None, &[]).unwrap();
    }

    #[test]
    fn later_failure_after_irreversible_step_is_partial() {
        let error = run("irreversible plan", |runner| {
            runner.irreversible_step(|| Ok(()))?;
            Err::<(), _>(BlError::ValueError("later read failed".to_owned()))
        })
        .expect_err("later failure must fail");

        assert!(matches!(
            error,
            BlError::PartialMutation {
                operation: "irreversible plan",
                completed_steps: 1,
                ..
            }
        ));
    }

    #[test]
    fn rollback_emits_structured_primary_and_rollback_diagnostics() {
        use crate::utils::test_tracing::with_capture;
        use tracing::Level;

        let graph = Rc::new(RefCell::new(RecordingGraph {
            fail_step: Some(2),
            fail_rollbacks: vec!["input", "output"],
            ..RecordingGraph::default()
        }));
        let (result, log) = with_capture(|| {
            run("recording zone", |runner| {
                runner.non_restorable_step(|| graph.borrow_mut().apply_node("input"))?;
                let graph_for_rollback = Rc::clone(&graph);
                runner.register_rollback(move || {
                    graph_for_rollback.borrow_mut().rollback_node("input")
                });
                runner.non_restorable_step(|| graph.borrow_mut().apply_node("output"))?;
                let graph_for_rollback = Rc::clone(&graph);
                runner.register_rollback(move || {
                    graph_for_rollback.borrow_mut().rollback_node("output")
                });
                runner.non_restorable_step(|| graph.borrow_mut().apply_pair())?;
                Ok(())
            })
        });
        result.expect_err("pair failure must be returned");

        assert_eq!(
            log.event_messages(),
            [
                "mutation rollback started",
                "rollback action failed",
                "rollback action failed",
                "mutation rollback completed",
            ]
        );

        let started = log.events_named("mutation rollback started")[0];
        assert_eq!(started.level, Level::DEBUG);
        assert_eq!(
            started.field_keys(),
            [
                "operation",
                "completed_steps",
                "irreversible_steps",
                "rollback_action_count",
                "primary_category",
            ]
        );
        assert_eq!(started.field("operation"), Some("recording zone"));
        assert_eq!(started.field("completed_steps"), Some("2"));
        assert_eq!(started.field("irreversible_steps"), Some("0"));
        assert_eq!(started.field("rollback_action_count"), Some("2"));
        assert_eq!(started.field("primary_category"), Some("partial_mutation"));

        let failures = log.events_named("rollback action failed");
        assert_eq!(failures.len(), 2, "one warning per failed rollback action");
        for (index, (event, expected)) in failures
            .iter()
            .zip(["rollback output failed", "rollback input failed"])
            .enumerate()
        {
            assert_eq!(event.level, Level::WARN);
            assert_eq!(
                event.field_keys(),
                ["operation", "rollback_action_index", "cleanup_category"]
            );
            assert_eq!(event.field("operation"), Some("recording zone"));
            assert_eq!(
                event.field("rollback_action_index"),
                Some(index.to_string().as_str()),
                "rollback actions are indexed in execution (reverse registration) order"
            );
            assert_eq!(event.field("cleanup_category"), Some("value"));
            assert!(!format!("{event:?}").contains(expected));
        }

        let completed = log.events_named("mutation rollback completed")[0];
        assert_eq!(completed.level, Level::DEBUG);
        assert_eq!(
            completed.field_keys(),
            ["operation", "failed_rollback_count"]
        );
        assert_eq!(completed.field("failed_rollback_count"), Some("2"));
    }

    #[test]
    fn rollback_trace_omits_private_paths_and_returned_pair_keeps_both_errors() {
        use crate::utils::test_tracing::with_capture;

        let primary_path = "/private/users/alice/primary.blend";
        let cleanup_path = "/private/users/alice/cleanup.blend";
        let (result, capture) = with_capture(|| {
            run("private operation", |runner| {
                runner.register_rollback(|| {
                    Err(BlError::ValueError(format!(
                        "rollback failed at {cleanup_path}"
                    )))
                });
                runner.non_restorable_step(|| {
                    Err(BlError::ValueError(format!(
                        "primary failed at {primary_path}"
                    )))
                })?;
                Ok(())
            })
        });

        let Err(BlError::PrimaryAndCleanup { primary, cleanup }) = result else {
            panic!("both errors must remain returned: {result:?}");
        };
        assert!(primary.to_string().contains(primary_path));
        assert!(cleanup.to_string().contains(cleanup_path));
        assert_eq!(
            capture.events_named("mutation rollback started")[0].field("primary_category"),
            Some("partial_mutation")
        );
        assert_eq!(
            capture.events_named("rollback action failed")[0].field("cleanup_category"),
            Some("value")
        );
        assert!(!format!("{capture:?}").contains(primary_path));
        assert!(!format!("{capture:?}").contains(cleanup_path));
    }

    #[test]
    fn successful_plan_emits_no_rollback_events() {
        use crate::utils::test_tracing::with_capture;

        let (result, log) = with_capture(|| {
            run("quiet plan", |runner| {
                runner.step(|| Ok(()))?;
                runner.register_rollback(|| Ok(()));
                Ok(())
            })
        });
        result.expect("successful plan must succeed");
        assert!(
            log.events.is_empty() && log.spans.is_empty(),
            "a committed plan must not emit rollback diagnostics: {log:?}"
        );
    }
}
