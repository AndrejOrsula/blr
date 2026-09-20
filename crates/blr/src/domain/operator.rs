//! Wire-neutral descriptions of Blender operator calls.

use std::{borrow::Cow, collections::HashSet, fmt, path::PathBuf};

/// Stable identity of a Blender operator (`bpy.ops.<module>.<name>`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct OperatorId {
    module: Cow<'static, str>,
    name: Cow<'static, str>,
}

impl OperatorId {
    /// Creates an operator identity from its `bpy.ops` module and operator name.
    pub fn new(module: impl Into<Cow<'static, str>>, name: impl Into<Cow<'static, str>>) -> Self {
        Self {
            module: module.into(),
            name: name.into(),
        }
    }

    /// Returns the `bpy.ops` module name.
    #[must_use]
    pub fn module(&self) -> &str {
        &self.module
    }

    /// Returns the operator name within the module.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// A wire-neutral Blender operator argument.
///
/// The production runtime adapter converts these values into Python objects. Keeping the value
/// closed over the argument kinds used by the hand layer makes requests inspectable and recordable
/// without starting Python. New variants can be added as other operator families cross this seam.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum OperatorValue {
    /// Boolean operator value.
    Bool(bool),
    /// Signed integer operator value.
    Signed(i64),
    /// Unsigned integer operator value.
    Unsigned(u64),
    /// Floating-point operator value.
    Float(f64),
    /// String or Blender enum-token operator value.
    String(String),
    /// Unordered set of string tokens.
    StringSet(HashSet<String>),
    /// Filesystem path, converted to Blender's required UTF-8 string at the runtime seam.
    Path(PathBuf),
}

impl From<bool> for OperatorValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i32> for OperatorValue {
    fn from(value: i32) -> Self {
        Self::Signed(i64::from(value))
    }
}

impl From<u32> for OperatorValue {
    fn from(value: u32) -> Self {
        Self::Unsigned(u64::from(value))
    }
}

impl From<f32> for OperatorValue {
    fn from(value: f32) -> Self {
        Self::Float(f64::from(value))
    }
}

impl From<String> for OperatorValue {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<&str> for OperatorValue {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<HashSet<String>> for OperatorValue {
    fn from(value: HashSet<String>) -> Self {
        Self::StringSet(value)
    }
}

impl From<PathBuf> for OperatorValue {
    fn from(value: PathBuf) -> Self {
        Self::Path(value)
    }
}

/// One status token returned by a Blender operator.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum OperatorStatus {
    /// The operator completed its action.
    Finished,
    /// The operator exited without completing its action.
    Cancelled,
    /// The operator remains active in modal execution.
    RunningModal,
    /// The operator passed the event through without completing synchronously.
    PassThrough,
    /// The operator handled an interface interaction without executing its action.
    Interface,
    /// A status token not known by this version of `blr`.
    Unknown(String),
}

impl OperatorStatus {
    /// Parses one Blender status token without applying an execution policy.
    #[must_use]
    pub fn from_token(token: impl Into<String>) -> Self {
        let token = token.into();
        match token.as_str() {
            "FINISHED" => Self::Finished,
            "CANCELLED" => Self::Cancelled,
            "RUNNING_MODAL" => Self::RunningModal,
            "PASS_THROUGH" => Self::PassThrough,
            "INTERFACE" => Self::Interface,
            _ => Self::Unknown(token),
        }
    }

    /// Returns the Blender token represented by this status.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Finished => "FINISHED",
            Self::Cancelled => "CANCELLED",
            Self::RunningModal => "RUNNING_MODAL",
            Self::PassThrough => "PASS_THROUGH",
            Self::Interface => "INTERFACE",
            Self::Unknown(token) => token,
        }
    }

    fn is_terminal(&self) -> bool {
        matches!(self, Self::Finished | Self::Cancelled | Self::Interface)
    }

    fn is_nonterminal(&self) -> bool {
        matches!(self, Self::RunningModal | Self::PassThrough)
    }

    fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown(_))
    }
}

/// A precise failure produced while parsing or validating a Blender operator outcome.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OperatorOutcomeError {
    /// The Python return value was not a set of string status tokens.
    MalformedStatusSet {
        /// Why the returned value was malformed.
        reason: String,
    },
    /// The operator returned an empty status set.
    EmptyStatusSet,
    /// The operator explicitly reported cancellation.
    Cancelled {
        /// The complete parsed status set.
        statuses: Vec<OperatorStatus>,
    },
    /// The operator returned a status that represents work still in progress.
    NonTerminal {
        /// The complete parsed status set.
        statuses: Vec<OperatorStatus>,
    },
    /// More than one terminal status was returned together.
    MixedTerminal {
        /// The complete parsed status set.
        statuses: Vec<OperatorStatus>,
    },
    /// The operator returned a token this version does not understand.
    UnknownStatus {
        /// The first unknown token found in the status set.
        status: String,
        /// The complete parsed status set.
        statuses: Vec<OperatorStatus>,
    },
    /// The operator returned one known terminal status other than `FINISHED`.
    UnexpectedTerminal {
        /// The complete parsed status set.
        statuses: Vec<OperatorStatus>,
    },
}

impl fmt::Display for OperatorOutcomeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MalformedStatusSet { reason } => {
                write!(formatter, "malformed Blender operator status set: {reason}")
            }
            Self::EmptyStatusSet => {
                write!(formatter, "Blender operator returned an empty status set")
            }
            Self::Cancelled { statuses } => {
                write!(
                    formatter,
                    "Blender operator returned CANCELLED: {statuses:?}"
                )
            }
            Self::NonTerminal { statuses } => {
                write!(
                    formatter,
                    "Blender operator returned a nonterminal status set: {statuses:?}"
                )
            }
            Self::MixedTerminal { statuses } => {
                write!(
                    formatter,
                    "Blender operator returned mixed terminal statuses: {statuses:?}"
                )
            }
            Self::UnknownStatus { status, statuses } => write!(
                formatter,
                "Blender operator returned unknown status {status:?}: {statuses:?}"
            ),
            Self::UnexpectedTerminal { statuses } => write!(
                formatter,
                "Blender operator returned an unexpected terminal status set: {statuses:?}"
            ),
        }
    }
}

impl std::error::Error for OperatorOutcomeError {}

/// Internal policy used when deciding whether a parsed operator outcome is acceptable.
///
/// `FinishedOnly` is the safe default. `AllowNonTerminal` is deliberately internal and must be
/// selected by a named caller that understands modal/event-driven operator semantics.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OperatorOutcomePolicy {
    /// Accept exactly the singleton `{FINISHED}` outcome.
    FinishedOnly,
    /// Accept a pure nonterminal outcome for an explicitly modal-aware internal caller.
    AllowNonTerminal,
}

/// Parsed, inspectable status set returned by one Blender operator invocation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperatorOutcome {
    statuses: Vec<OperatorStatus>,
}

impl OperatorOutcome {
    /// Parses a status set without deciding whether the caller accepts the outcome.
    ///
    /// The iterator represents the already-extracted contents of Blender's Python `set`. The
    /// returned statuses are sorted by their wire token so an unordered Python set remains
    /// deterministic for tracing, tests, and error messages.
    pub fn from_statuses<I, S>(statuses: I) -> Result<Self, OperatorOutcomeError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut parsed = Vec::new();
        for token in statuses {
            let token = token.as_ref();
            if token.trim().is_empty() {
                return Err(OperatorOutcomeError::MalformedStatusSet {
                    reason: "status tokens must be non-empty strings".to_owned(),
                });
            }

            let status = OperatorStatus::from_token(token.to_owned());
            if parsed.contains(&status) {
                return Err(OperatorOutcomeError::MalformedStatusSet {
                    reason: format!("duplicate status token {:?}", status.as_str()),
                });
            }
            parsed.push(status);
        }

        if parsed.is_empty() {
            return Err(OperatorOutcomeError::EmptyStatusSet);
        }

        parsed.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
        Ok(Self { statuses: parsed })
    }

    /// Returns the normal successful Blender outcome `{FINISHED}`.
    #[must_use]
    pub fn finished() -> Self {
        Self {
            statuses: vec![OperatorStatus::Finished],
        }
    }

    /// Returns the parsed status tokens in deterministic order.
    #[must_use]
    pub fn statuses(&self) -> &[OperatorStatus] {
        &self.statuses
    }

    /// Returns whether this outcome is exactly `{FINISHED}`.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.statuses.as_slice() == [OperatorStatus::Finished]
    }

    /// Applies the safe finished-only policy.
    pub fn require_finished(&self) -> Result<(), OperatorOutcomeError> {
        self.enforce(OperatorOutcomePolicy::FinishedOnly)
    }

    pub(crate) fn enforce(
        &self,
        policy: OperatorOutcomePolicy,
    ) -> Result<(), OperatorOutcomeError> {
        if let Some(status) = self.statuses.iter().find(|status| status.is_unknown()) {
            return Err(OperatorOutcomeError::UnknownStatus {
                status: status.as_str().to_owned(),
                statuses: self.statuses.clone(),
            });
        }

        let terminal_count = self
            .statuses
            .iter()
            .filter(|status| status.is_terminal())
            .count();
        if terminal_count > 1 {
            return Err(OperatorOutcomeError::MixedTerminal {
                statuses: self.statuses.clone(),
            });
        }

        if self
            .statuses
            .iter()
            .any(|status| matches!(status, OperatorStatus::Cancelled))
        {
            return Err(OperatorOutcomeError::Cancelled {
                statuses: self.statuses.clone(),
            });
        }

        if self.statuses.iter().any(OperatorStatus::is_nonterminal) {
            if policy == OperatorOutcomePolicy::AllowNonTerminal && terminal_count == 0 {
                return Ok(());
            }
            return Err(OperatorOutcomeError::NonTerminal {
                statuses: self.statuses.clone(),
            });
        }

        if self.is_finished() {
            return Ok(());
        }

        Err(OperatorOutcomeError::UnexpectedTerminal {
            statuses: self.statuses.clone(),
        })
    }
}

/// Ordered keyword arguments for a Blender operator request.
///
/// Re-inserting a name replaces its value without changing its position. This matches Python
/// keyword-dictionary semantics while preserving deterministic request inspection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OperatorArguments {
    values: Vec<(Cow<'static, str>, OperatorValue)>,
}

impl OperatorArguments {
    /// Creates an empty argument collection.
    #[must_use]
    pub const fn new() -> Self {
        Self { values: Vec::new() }
    }

    /// Inserts or replaces one named argument, returning the replaced value when present.
    pub fn insert(
        &mut self,
        name: impl Into<Cow<'static, str>>,
        value: impl Into<OperatorValue>,
    ) -> Option<OperatorValue> {
        let name = name.into();
        let value = value.into();
        if let Some((_, current)) = self
            .values
            .iter_mut()
            .find(|(current_name, _)| current_name == &name)
        {
            return Some(std::mem::replace(current, value));
        }
        self.values.push((name, value));
        None
    }

    /// Adds one named argument and returns the updated collection.
    #[must_use]
    pub fn with(
        mut self,
        name: impl Into<Cow<'static, str>>,
        value: impl Into<OperatorValue>,
    ) -> Self {
        let _ = self.insert(name, value);
        self
    }

    /// Returns the value for `name`, if present.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&OperatorValue> {
        self.values
            .iter()
            .find_map(|(current, value)| (current.as_ref() == name).then_some(value))
    }

    /// Iterates over argument names and values in insertion order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &OperatorValue)> {
        self.values
            .iter()
            .map(|(name, value)| (name.as_ref(), value))
    }

    /// Returns the number of arguments.
    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Returns whether there are no arguments.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

/// Complete, inspectable request for one Blender operator execution.
#[derive(Clone, Debug, PartialEq)]
pub struct OperatorRequest {
    operator: OperatorId,
    arguments: OperatorArguments,
}

impl OperatorRequest {
    /// Creates a request from an operator identity and its keyword arguments.
    #[must_use]
    pub fn new(operator: OperatorId, arguments: OperatorArguments) -> Self {
        Self {
            operator,
            arguments,
        }
    }

    /// Returns the requested operator identity.
    #[must_use]
    pub fn operator(&self) -> &OperatorId {
        &self.operator
    }

    /// Returns the requested keyword arguments.
    #[must_use]
    pub fn arguments(&self) -> &OperatorArguments {
        &self.arguments
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_replace_in_place_and_preserve_domain_values() {
        let mut arguments = OperatorArguments::new();
        assert!(arguments.insert("enabled", true).is_none());
        assert_eq!(
            arguments.insert("enabled", false),
            Some(OperatorValue::Bool(true))
        );
        let _ = arguments.insert("filepath", PathBuf::from("scene.blend"));

        assert_eq!(arguments.len(), 2);
        assert_eq!(arguments.get("enabled"), Some(&OperatorValue::Bool(false)));
        assert_eq!(
            arguments.get("filepath"),
            Some(&OperatorValue::Path(PathBuf::from("scene.blend")))
        );
        assert_eq!(
            arguments.iter().map(|(name, _)| name).collect::<Vec<_>>(),
            ["enabled", "filepath"]
        );
    }

    #[test]
    fn operator_outcome_parser_accepts_finished_and_sorts_set_tokens() {
        let outcome = OperatorOutcome::from_statuses(["FINISHED"]).unwrap();

        assert!(outcome.is_finished());
        assert_eq!(outcome.statuses(), &[OperatorStatus::Finished]);
    }

    #[test]
    fn operator_outcome_parser_rejects_empty_and_malformed_statuses() {
        assert!(matches!(
            OperatorOutcome::from_statuses(std::iter::empty::<&str>()),
            Err(OperatorOutcomeError::EmptyStatusSet)
        ));
        assert!(matches!(
            OperatorOutcome::from_statuses([""]),
            Err(OperatorOutcomeError::MalformedStatusSet { .. })
        ));
    }

    #[test]
    fn operator_outcome_policy_reports_cancelled_unknown_mixed_and_unexpected_statuses() {
        let cancelled = OperatorOutcome::from_statuses(["CANCELLED"]).unwrap();
        assert!(matches!(
            cancelled.require_finished(),
            Err(OperatorOutcomeError::Cancelled { .. })
        ));

        let unknown = OperatorOutcome::from_statuses(["FUTURE_STATUS"]).unwrap();
        assert!(matches!(
            unknown.require_finished(),
            Err(OperatorOutcomeError::UnknownStatus { .. })
        ));

        let mixed = OperatorOutcome::from_statuses(["FINISHED", "INTERFACE"]).unwrap();
        assert!(matches!(
            mixed.require_finished(),
            Err(OperatorOutcomeError::MixedTerminal { .. })
        ));

        let interface = OperatorOutcome::from_statuses(["INTERFACE"]).unwrap();
        assert!(matches!(
            interface.require_finished(),
            Err(OperatorOutcomeError::UnexpectedTerminal { .. })
        ));
    }

    #[test]
    fn operator_outcome_nonterminal_requires_explicit_internal_policy() {
        let running = OperatorOutcome::from_statuses(["RUNNING_MODAL"]).unwrap();

        assert!(matches!(
            running.require_finished(),
            Err(OperatorOutcomeError::NonTerminal { .. })
        ));
        assert!(
            running
                .enforce(OperatorOutcomePolicy::AllowNonTerminal)
                .is_ok()
        );
    }
}
