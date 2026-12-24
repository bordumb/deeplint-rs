use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Severity {
    Error,
    Advisory,
    Off,
}

impl Severity {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "error" => Some(Self::Error),
            "advisory" => Some(Self::Advisory),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Advisory => "advisory",
            Self::Off => "off",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Context {
    pub target: String,
    pub features: Vec<String>,
    pub default_features: bool,
    pub packages: Vec<String>,
    pub target_kinds: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Coupling {
    pub fan_in: usize,
    pub fan_out: usize,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct StructureSnapshot {
    pub crate_dependencies: BTreeSet<String>,
    pub module_edges: BTreeSet<String>,
    pub module_coupling: BTreeMap<String, Coupling>,
    pub unsafe_sites: usize,
    pub allow_attributes: usize,
    pub module_pub_items: BTreeMap<String, usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    pub schema_version: u8,
    #[serde(rename = "type")]
    pub record_type: &'static str,
    pub rule: &'static str,
    pub severity: &'static str,
    pub path: String,
    pub line: usize,
    pub column: usize,
    pub message: String,
    pub evidence: Value,
}

#[derive(Clone, Debug, Serialize)]
pub struct Diagnostic {
    pub schema_version: u8,
    #[serde(rename = "type")]
    pub record_type: &'static str,
    pub code: String,
    pub message: Box<str>,
    pub path: Option<Box<str>>,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

impl Diagnostic {
    pub fn new(code: impl Into<String>, message: impl Into<String>, path: Option<String>) -> Self {
        Self {
            schema_version: 1,
            record_type: "diagnostic",
            code: code.into(),
            message: message.into().into_boxed_str(),
            path: path.map(String::into_boxed_str),
            line: None,
            column: None,
        }
    }

    pub fn at(code: impl Into<String>, message: impl Into<String>, site: Site) -> Self {
        Self {
            schema_version: 1,
            record_type: "diagnostic",
            code: code.into(),
            message: message.into().into_boxed_str(),
            path: Some(site.path.into_boxed_str()),
            line: Some(site.line),
            column: Some(site.column),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Site {
    pub path: String,
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug)]
pub struct Module {
    pub name: String,
    pub target: String,
    pub path: PathBuf,
    pub site: Site,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct Import {
    pub from: String,
    pub target: String,
    pub raw: String,
    pub alias: Option<String>,
    pub public: bool,
    pub module_level: bool,
    pub site: Site,
    pub selected: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UseKind {
    /// A called function, including `self.name()` as `Self::name`.
    Call,
    /// Any other expression path, such as a function passed by name.
    Value,
    Type,
    Macro,
    /// A method on something other than `self`.
    Method,
    Async,
}

/// What protects one package, and what it has lost.
#[derive(Clone, Debug)]
pub struct GuardrailFact {
    pub package: String,
    /// Lints that are denied, or have a configured list of banned items.
    pub guarded: BTreeSet<String>,
    pub losses: Vec<GuardrailLoss>,
}

#[derive(Clone, Debug)]
pub struct GuardrailLoss {
    pub shape: &'static str,
    pub lost: Vec<String>,
    pub site: Site,
}

/// `#![allow(..)]` without a reason at the root of a library or binary.
#[derive(Clone, Debug)]
pub struct CrateAllowFact {
    pub package: String,
    pub lints: Vec<String>,
    pub site: Site,
}

/// What a method is called on, as far as syntax tells.
#[derive(Clone, Debug)]
pub enum Receiver {
    SelfValue,
    /// A parameter; locals are replaced by what they were set to.
    Parameter(String),
    Field(Box<Receiver>, String),
    /// The result of a method.
    Returned(Box<Receiver>, String),
    /// The result of a function, or a value of a named type.
    Called(String),
}

/// A name as written, before imports are applied.
#[derive(Clone, Debug)]
pub struct PathUse {
    pub kind: UseKind,
    pub path: String,
    pub receiver: Option<Receiver>,
    pub has_arguments: bool,
    pub site: Site,
}

/// An item as written, without the methods that are recorded as functions.
#[derive(Clone)]
pub struct Declaration {
    pub item: syn::Item,
    pub path: String,
    pub module: String,
    pub target: String,
    pub is_test: bool,
    pub selected: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReceiverKind {
    Value,
    Ref,
    RefMut,
}

#[derive(Clone)]
pub struct Function {
    pub name: String,
    pub module: String,
    pub target: String,
    pub site: Site,
    pub end_line: usize,
    pub is_public: bool,
    pub is_doc_hidden: bool,
    pub is_index_impl: bool,
    pub is_trait_impl: bool,
    pub is_library: bool,
    pub is_test: bool,
    pub is_async: bool,
    pub receiver_kind: Option<ReceiverKind>,
    pub params: Vec<String>,
    pub param_types: Vec<String>,
    pub return_type_paths: Vec<String>,
    /// Parameters with a plain name, and their types.
    pub inputs: Vec<(String, syn::Type)>,
    /// Generic parameters and the traits they must implement, one per pair.
    pub bounds: Vec<(String, String)>,
    /// The trait, as written, when this is a method of a trait impl.
    pub implements: Option<String>,
    pub body: syn::Block,
    pub output: syn::ReturnType,
    /// Documentation text, one line per `#[doc]` attribute.
    pub doc: String,
    /// Comments inside the function, line by line in source order.
    pub comments: Vec<Comment>,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct Comment {
    pub line: usize,
    pub text: String,
    /// The comment is the only thing on its line.
    pub standalone: bool,
}

#[derive(Clone, Debug)]
pub struct PubField {
    pub name: String,
    pub type_paths: Vec<String>,
    pub site: Site,
}

#[derive(Clone, Debug)]
pub struct StructFact {
    pub name: String,
    pub target: String,
    pub site: Site,
    pub is_public: bool,
    pub is_externally_visible: bool,
    pub is_config_or_cli_dto: bool,
    pub is_test: bool,
    pub status_field: Option<String>,
    pub bool_fields: Vec<String>,
    pub option_fields: Vec<String>,
    pub pub_fields: Vec<PubField>,
    pub module: String,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct EnumFact {
    pub name: String,
    pub ident: String,
    pub module: String,
    pub target: String,
    pub package: String,
    pub site: Site,
    pub variants: Vec<String>,
    pub is_public: bool,
    pub is_non_exhaustive: bool,
    pub is_test: bool,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct ValidatorFact {
    pub struct_name: String,
    pub module: String,
    pub method_name: String,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct PublicItemFact {
    pub name: String,
    pub module: String,
    pub target: String,
    pub kind: &'static str,
    pub site: Site,
    pub is_library: bool,
    pub is_bin: bool,
    pub is_test: bool,
    pub is_ffi: bool,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct TraitFact {
    pub name: String,
    pub module: String,
    pub site: Site,
    pub required_methods: Vec<String>,
    pub total_methods: usize,
    pub is_sealed: bool,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct UnsafeFact {
    pub owner: String,
    pub module: String,
    pub kind: &'static str,
    pub site: Site,
    pub has_safety_comment: bool,
    pub is_test: bool,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct AllowAttrFact {
    pub module: String,
    pub site: Site,
    pub is_test: bool,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct FeatureCfgFact {
    pub package: String,
    pub module: String,
    pub feature: String,
    pub negated: bool,
    pub is_non_prod: bool,
    pub is_noop_macro: bool,
    pub site: Site,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct ExclusiveFeatureGuard {
    pub module: String,
    pub features: Vec<String>,
    pub is_non_prod: bool,
    pub site: Site,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct AmbientStaticFact {
    pub owner: String,
    pub module: String,
    pub kind: String,
    pub site: Site,
    pub is_library: bool,
    pub is_test: bool,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct TestHazardFact {
    pub owner: String,
    pub module: String,
    pub hazard_kind: &'static str,
    pub detail: String,
    pub site: Site,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct WeakTestFact {
    pub owner: String,
    pub module: String,
    pub kind: &'static str,
    pub detail: String,
    pub site: Site,
    pub selected: bool,
}
