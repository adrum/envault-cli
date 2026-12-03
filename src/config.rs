//! `.envault.json`: the per-project file the Node CLI also reads and writes.
//! It holds a list of connections (server + app), each with its API token.
//! Older single-object files and the legacy `appId`/`domain` keys are
//! upgraded on read, as the Node CLI does.

use std::{fs, path::Path};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const FILE: &str = ".envault.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub server: String,
    /// The app id. Named `environment` for compatibility with the Node CLI,
    /// which predates environments.
    pub environment: String,
    pub auth_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    /// The environment slug pulls default to, when one was chosen.
    #[serde(
        default,
        rename = "envaultEnvironment",
        skip_serializing_if = "Option::is_none"
    )]
    pub env: Option<String>,
}

impl Connection {
    pub fn filename(&self) -> &str {
        self.filename.as_deref().unwrap_or(".env")
    }
}

/// Every connection in the file, upgraded to the current shape.
pub fn load(dir: &Path) -> Result<Vec<Connection>> {
    let path = dir.join(FILE);
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    };

    let parsed: Value = serde_json::from_str(&raw)
        .with_context(|| format!("{} is not valid JSON", path.display()))?;
    let items = match parsed {
        Value::Array(items) => items,
        single => vec![single],
    };

    items
        .into_iter()
        .map(|mut item| {
            if let Value::Object(map) = &mut item {
                if let Some(app_id) = map.remove("appId") {
                    map.entry("environment").or_insert(app_id);
                }
                if let Some(domain) = map.remove("domain") {
                    map.entry("server").or_insert(domain);
                }
                // App ids were sometimes stored as numbers.
                if let Some(Value::Number(n)) = map.get("environment").cloned() {
                    map.insert("environment".into(), Value::String(n.to_string()));
                }
            }
            serde_json::from_value(item)
                .context("a connection in .envault.json is missing server, app or token")
        })
        .collect()
}

/// The connection for `server` + `app`, or the first one when neither is given.
pub fn find(
    connections: &[Connection],
    server: Option<&str>,
    app: Option<&str>,
) -> Option<Connection> {
    match (server, app) {
        (None, None) => connections.first().cloned(),
        _ => connections
            .iter()
            .find(|c| {
                server.is_none_or(|s| c.server == s) && app.is_none_or(|a| c.environment == a)
            })
            .cloned(),
    }
}

/// Adds or replaces the connection for its server + app.
pub fn save(dir: &Path, connection: &Connection) -> Result<()> {
    let mut connections = load(dir)?;
    match connections
        .iter_mut()
        .find(|c| c.server == connection.server && c.environment == connection.environment)
    {
        Some(existing) => *existing = connection.clone(),
        None => connections.push(connection.clone()),
    }
    fs::write(dir.join(FILE), serde_json::to_string(&connections)?)
        .with_context(|| format!("writing {FILE}"))
}

/// Adds `.envault.json` to an existing `.gitignore`, since it holds an API
/// token. Returns whether it was added.
pub fn ignore_in_git(dir: &Path) -> Result<bool> {
    let path = dir.join(".gitignore");
    let Ok(contents) = fs::read_to_string(&path) else {
        return Ok(false);
    };
    if contents
        .lines()
        .any(|line| line.trim() == FILE || line.trim() == format!("/{FILE}"))
    {
        return Ok(false);
    }
    let separator = if contents.is_empty() || contents.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    fs::write(&path, format!("{contents}{separator}{FILE}\n"))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_node_cli_array_format() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE), r#"[{"authToken":"1|abc","environment":"3","filename":".env","server":"envault.test"}]"#).unwrap();

        let connections = load(dir.path()).unwrap();
        assert_eq!(connections[0].server, "envault.test");
        assert_eq!(connections[0].environment, "3");
        assert_eq!(connections[0].auth_token, "1|abc");
        assert_eq!(connections[0].env, None);
    }

    #[test]
    fn upgrades_legacy_single_object_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(FILE),
            r#"{"authToken":"t","appId":7,"domain":"old.test"}"#,
        )
        .unwrap();

        let connection = &load(dir.path()).unwrap()[0];
        assert_eq!(
            (connection.server.as_str(), connection.environment.as_str()),
            ("old.test", "7")
        );
        assert_eq!(connection.filename(), ".env");
    }

    #[test]
    fn save_replaces_the_matching_connection_and_keeps_others() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = Connection {
            server: "a.test".into(),
            environment: "1".into(),
            auth_token: "x".into(),
            filename: None,
            env: None,
        };
        let b = Connection {
            server: "b.test".into(),
            ..a.clone()
        };
        save(dir.path(), &a).unwrap();
        save(dir.path(), &b).unwrap();
        a.auth_token = "y".into();
        save(dir.path(), &a).unwrap();

        let connections = load(dir.path()).unwrap();
        assert_eq!(connections.len(), 2);
        assert_eq!(
            find(&connections, Some("a.test"), Some("1"))
                .unwrap()
                .auth_token,
            "y"
        );
        assert_eq!(find(&connections, None, None).unwrap().server, "a.test");
    }

    #[test]
    fn adds_the_config_to_gitignore_once() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".gitignore"), "/vendor").unwrap();

        assert!(ignore_in_git(dir.path()).unwrap());
        assert!(!ignore_in_git(dir.path()).unwrap());
        assert_eq!(
            fs::read_to_string(dir.path().join(".gitignore")).unwrap(),
            "/vendor\n.envault.json\n"
        );
    }
}
