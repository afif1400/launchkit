pub mod debug_statements;
#[cfg(test)]
mod debug_statements_tests;
pub mod env_parity;
#[cfg(test)]
mod env_parity_tests;
pub mod image_optimization;
#[cfg(test)]
mod image_optimization_tests;
pub mod license;
#[cfg(test)]
mod license_tests;
pub mod secrets;
#[cfg(test)]
mod secrets_tests;

use super::config::PreflightConfig;
use super::report::{go_string, go_strings};
use super::GoString;
use serde::Serialize;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warn,
    Error,
}

/// Go's `checks.FileCoverage`, in its JSON field order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct FileCoverage {
    pub scanned: usize,
    pub oversized: usize,
    #[serde(rename = "unreadable_paths")]
    pub unreadable: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub bundled: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub excluded_lockfiles: usize,
    #[serde(rename = "size_limit_bytes")]
    pub size_limit: usize,
    #[serde(skip_serializing_if = "Vec::is_empty", serialize_with = "go_strings")]
    pub examples: Vec<GoString>,
}

impl FileCoverage {
    pub fn example(&mut self, path: &[u8], reason: &str) {
        if self.examples.len() < 5 {
            let text = [b"Not scanned: ", path, b" (", reason.as_bytes(), b")"].concat();
            self.examples.push(text.into());
        }
    }
}

/// Go's `checks.CheckResult`, in `output.JSONCheckResult` field order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CheckResult {
    pub id: &'static str,
    pub title: &'static str,
    pub passed: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub skipped: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub inconclusive: bool,
    pub severity: Severity,
    #[serde(skip_serializing_if = "String::is_empty", serialize_with = "go_string")]
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_coverage: Option<FileCoverage>,
    #[serde(skip_serializing_if = "Vec::is_empty", serialize_with = "go_strings")]
    pub finding_ids: Vec<GoString>,
    #[serde(skip_serializing_if = "Vec::is_empty", serialize_with = "go_strings")]
    pub suggestions: Vec<GoString>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !b
}

pub struct Context<'a> {
    pub root: &'a Path,
    pub config: &'a PreflightConfig,
}

pub struct Check {
    pub id: &'static str,
    pub title: &'static str,
    pub run: fn(&Context) -> CheckResult,
}

/// The checks the Rust engine runs. Every other ID still needs the Go engine.
const PORTED: &[Check] = &[
    Check {
        id: "debug_statements",
        title: "Debug statements",
        run: debug_statements::run,
    },
    Check {
        id: "env_parity",
        title: "Environment variables",
        run: env_parity::run,
    },
    Check {
        id: "image_optimization",
        title: "Image optimization",
        run: image_optimization::run,
    },
    Check {
        id: "license",
        title: "LICENSE file",
        run: license::run,
    },
    Check {
        id: "secrets",
        title: "Secrets scan",
        run: secrets::run,
    },
];

pub fn ported_ids() -> Vec<&'static str> {
    PORTED.iter().map(|c| c.id).collect()
}

pub fn ported(id: &str) -> Option<&'static Check> {
    PORTED.iter().find(|c| c.id == id)
}

/// Go's `runOneCheck`: a panicking check reports itself as failed instead
/// of taking the scan down.
pub fn run_one(check: &Check, ctx: &Context) -> CheckResult {
    let hook = panic::take_hook();
    panic::set_hook(Box::new(|_| {}));
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| (check.run)(ctx)));
    panic::set_hook(hook);
    outcome.unwrap_or_else(|payload| {
        let text = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        CheckResult {
            id: check.id,
            title: check.title,
            passed: false,
            skipped: false,
            inconclusive: false,
            severity: Severity::Error,
            message: format!("Check failed: panic: {text}"),
            file_coverage: None,
            finding_ids: Vec::new(),
            suggestions: Vec::new(),
        }
    })
}
