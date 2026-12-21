use serde::{Deserialize, Serialize};
use serde_json::Value;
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

#[derive(Clone)]
pub struct Function {
    pub name: String,
    pub site: Site,
    pub end_line: usize,
    pub is_public: bool,
    pub is_library: bool,
    pub is_test: bool,
    pub params: Vec<String>,
    pub body: syn::Block,
    pub output: syn::ReturnType,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct StructFact {
    pub name: String,
    pub site: Site,
    pub status_field: Option<String>,
    pub option_fields: Vec<String>,
    pub module: String,
    pub selected: bool,
}
