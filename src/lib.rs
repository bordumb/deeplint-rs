//! Typed source facts, analysis rules, adapters and reporting contracts for deeplint-rs.

pub(crate) mod call_resolution;
pub mod compare;
pub mod config;
pub(crate) mod io_operations;
pub mod model;
pub mod rules;
pub(crate) mod rules_common;
pub(crate) mod rules_extended;
pub(crate) mod rules_failures;
pub(crate) mod rules_guardrails;
pub(crate) mod rules_restricted;
pub(crate) mod rules_sans_io;
pub(crate) mod rules_slop;
pub mod similar;
pub(crate) mod similar_functions;
pub(crate) mod similar_git;
pub mod skills;
pub mod source;
pub(crate) mod source_facts;
pub mod source_guardrails;
pub(crate) mod source_path_uses;
pub(crate) mod source_test_facts;
pub(crate) mod source_test_helpers;
