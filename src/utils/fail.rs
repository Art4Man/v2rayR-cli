use serde_json::{json, Value};

/// Exit codes of the program. 2 is a wrong command line and comes from clap.
pub const NOT_CONNECTED: u8 = 3;
pub const NO_TRAFFIC: u8 = 4;
pub const NOT_FOUND: u8 = 5;
pub const OFFLINE: u8 = 6;

/// An error that scripts can tell apart by its code and exit status.
#[derive(Debug)]
pub struct Fail {
    pub code: &'static str,
    pub exit: u8,
    pub message: String,
    pub hint: String,
    /// `{id, name}` of everything an ambiguous name could mean
    pub matches: Vec<Value>,
}

impl Fail {
    pub fn new(code: &'static str, exit: u8, message: impl Into<String>, hint: &str) -> Self {
        Self {
            code,
            exit,
            message: message.into(),
            hint: hint.to_string(),
            matches: Vec::new(),
        }
    }

    /// The one item a query means.
    pub fn unless_single<'a, T>(
        what: &'static str,
        query: &str,
        found: Vec<&'a T>,
        describe: impl Fn(&T) -> (String, String),
    ) -> Result<&'a T, Self> {
        if let [one] = found[..] {
            return Ok(one);
        }
        let list = match what {
            "server" => "v2rayr server list",
            _ => "v2rayr sub list",
        };
        let title = what[..1].to_uppercase() + &what[1..];
        if found.is_empty() {
            let code = match what {
                "server" => "server_not_found",
                _ => "subscription_not_found",
            };
            let message = format!("{} not found: {}", title, query);
            return Err(Self::new(code, NOT_FOUND, message, list));
        }
        let names: Vec<(String, String)> = found.into_iter().map(describe).collect();
        let shown: Vec<String> = names
            .iter()
            .map(|(id, name)| format!("{} ({})", crate::utils::text::short_id(id), name))
            .collect();
        let message = format!("'{}' could be any of: {}", query, shown.join(", "));
        let mut fail = Self::new(
            "ambiguous",
            NOT_FOUND,
            message,
            "Use the ID instead of the name",
        );
        let as_json = |(id, name)| json!({ "id": id, "name": name });
        fail.matches = names.into_iter().map(as_json).collect();
        Err(fail)
    }
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Fail {}
