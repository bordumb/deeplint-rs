//! Typed source facts, analysis rules, adapters and reporting contracts for deeplint-rs.

pub mod compare;
pub mod config;
pub mod model;
pub mod rules;
pub(crate) mod rules_common;
pub(crate) mod rules_extended;
pub(crate) mod rules_failures;
pub(crate) mod rules_slop;
pub mod similar;
pub(crate) mod similar_functions;
pub(crate) mod similar_git;
pub mod source;
pub(crate) mod source_facts;
pub(crate) mod source_test_facts;
pub(crate) mod source_test_helpers;
