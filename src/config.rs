//! Where the CLI keeps its connections: one central file,
//! `$XDG_CONFIG_HOME/envault/projects.json` (`~/.config/envault/` by default,
//! `%APPDATA%\envault\` on Windows), keyed by project folder. Nothing is
//! written into projects, so no token is left in a working tree.
//!
//! Projects set up with the Node CLI (or CLI 0.1) have a `.envault.json` in
//! the project folder instead. It's still read, and can be moved into the
//! central file.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The per-project file older versions wrote.
pub const LEGACY_FILE: &str = ".envault.json";

const STORE_FILE: &str = "projects.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub server: String,
    /// The app id. Named `environment` for compatibility with the Node CLI,
    /// which predates environments.
    pub environment: String,
    /// An API token from a setup command. Absent for projects linked with
    /// `envault link`, which use your `envault login` for the server instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_token: Option<String>,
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

    fn same_target(&self, other: &Connection) -> bool {
        self.server == other.server && self.environment == other.environment
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    /// Project folder (absolute) → its connections.
    #[serde(default)]
    projects: BTreeMap<String, Vec<Connection>>,
}

/// Where a project's connections were found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Central,
    /// A `.envault.json` in the project folder.
    Legacy(PathBuf),
}

#[derive(Debug, Clone)]
pub struct Project {
    pub root: PathBuf,
    pub connections: Vec<Connection>,
    pub source: Source,
}

/// The CLI's config folder: `ENVAULT_CONFIG_DIR`, else `$XDG_CONFIG_HOME/envault`,
/// else `~/.config/envault` (`%APPDATA%\envault` on Windows).
pub fn store_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("ENVAULT_CONFIG_DIR") {
        return Ok(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir).join("envault"));
    }
    if cfg!(windows) {
        return dirs::config_dir()
            .map(|d| d.join("envault"))
            .context("can't find the app data folder");
    }
    dirs::home_dir()
        .map(|home| home.join(".config").join("envault"))
        .context("can't find your home folder")
}

fn key(root: &Path) -> String {
    root.to_string_lossy().into_owned()
}

fn read_store(store: &Path) -> Result<Store> {
    read_private(store, STORE_FILE)
}

fn write_store(store: &Path, contents: &Store) -> Result<()> {
    write_private(store, STORE_FILE, contents)
}

/// Reads a JSON file from the config folder, or its default when missing.
pub fn read_private<T: Default + for<'de> Deserialize<'de>>(store: &Path, file: &str) -> Result<T> {
    let path = store.join(file);
    match fs::read(&path) {
        Ok(raw) => {
            serde_json::from_slice(&raw).with_context(|| format!("{} is not valid", path.display()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}

/// Writes a JSON file to the config folder readable only by you, since the
/// files hold tokens. Writes to a temporary file first, so a crash can't
/// leave a half-written file behind.
pub fn write_private<T: Serialize>(store: &Path, file: &str, contents: &T) -> Result<()> {
    fs::create_dir_all(store).with_context(|| format!("creating {}", store.display()))?;
    let path = store.join(file);
    let temp = store.join(format!(".{file}.{}", std::process::id()));
    fs::write(&temp, serde_json::to_vec_pretty(contents)?)
        .with_context(|| format!("writing {}", temp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(store, fs::Permissions::from_mode(0o700))?;
        fs::set_permissions(&temp, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(&temp, &path).with_context(|| format!("writing {}", path.display()))
}

/// The project `dir` belongs to: the nearest folder at or above it with
/// connections, in the central store or in a `.envault.json`.
pub fn find_project(store: &Path, dir: &Path) -> Result<Option<Project>> {
    let central = read_store(store)?;

    for folder in dir.ancestors() {
        if let Some(connections) = central.projects.get(&key(folder)).filter(|c| !c.is_empty()) {
            return Ok(Some(Project {
                root: folder.to_path_buf(),
                connections: connections.clone(),
                source: Source::Central,
            }));
        }
        let legacy = folder.join(LEGACY_FILE);
        if legacy.is_file() {
            let connections = load_legacy(&legacy)?;
            if !connections.is_empty() {
                return Ok(Some(Project {
                    root: folder.to_path_buf(),
                    connections,
                    source: Source::Legacy(legacy),
                }));
            }
        }
    }

    Ok(None)
}

/// Adds or replaces the project's connection to the same server and app.
pub fn save(store: &Path, root: &Path, connection: &Connection) -> Result<()> {
    let mut central = read_store(store)?;
    let connections = central.projects.entry(key(root)).or_default();
    match connections.iter_mut().find(|c| c.same_target(connection)) {
        Some(existing) => *existing = connection.clone(),
        None => connections.push(connection.clone()),
    }
    write_store(store, &central)
}

/// Moves a project's `.envault.json` into the central store and deletes it.
pub fn migrate_legacy(store: &Path, root: &Path, legacy: &Path) -> Result<()> {
    for connection in load_legacy(legacy)? {
        save(store, root, &connection)?;
    }
    fs::remove_file(legacy).with_context(|| format!("removing {}", legacy.display()))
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

/// Reads a `.envault.json`, upgrading single-object files and the legacy
/// `appId`/`domain` keys as the Node CLI does.
fn load_legacy(path: &Path) -> Result<Vec<Connection>> {
    let raw = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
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
                if let Some(Value::Number(n)) = map.get("environment").cloned() {
                    map.insert("environment".into(), Value::String(n.to_string()));
                }
            }
            serde_json::from_value(item).with_context(|| {
                format!(
                    "a connection in {} is missing server, app or token",
                    path.display()
                )
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection(server: &str, app: &str, token: &str) -> Connection {
        Connection {
            server: server.into(),
            environment: app.into(),
            auth_token: Some(token.into()),
            filename: None,
            env: None,
        }
    }

    #[test]
    fn saves_centrally_and_finds_the_project_from_a_subfolder() {
        let store = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let nested = project.path().join("app/Http");
        fs::create_dir_all(&nested).unwrap();

        save(
            store.path(),
            project.path(),
            &connection("a.test", "1", "x"),
        )
        .unwrap();

        let found = find_project(store.path(), &nested).unwrap().unwrap();
        assert_eq!(found.root, project.path());
        assert_eq!(found.source, Source::Central);
        assert_eq!(found.connections[0].auth_token.as_deref(), Some("x"));
        assert!(
            !project.path().join(LEGACY_FILE).exists(),
            "nothing is written into the project"
        );
    }

    #[test]
    fn the_store_is_private_to_its_owner() {
        let store = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        save(
            store.path(),
            project.path(),
            &connection("a.test", "1", "x"),
        )
        .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(store.path().join(STORE_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn save_replaces_the_matching_connection_and_keeps_others() {
        let store = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        save(
            store.path(),
            project.path(),
            &connection("a.test", "1", "x"),
        )
        .unwrap();
        save(
            store.path(),
            project.path(),
            &connection("b.test", "1", "x"),
        )
        .unwrap();
        save(
            store.path(),
            project.path(),
            &connection("a.test", "1", "y"),
        )
        .unwrap();

        let connections = find_project(store.path(), project.path())
            .unwrap()
            .unwrap()
            .connections;
        assert_eq!(connections.len(), 2);
        assert_eq!(
            find(&connections, Some("a.test"), Some("1"))
                .unwrap()
                .auth_token
                .as_deref(),
            Some("y")
        );
        assert_eq!(find(&connections, None, None).unwrap().server, "a.test");
    }

    #[test]
    fn reads_and_migrates_a_node_cli_project_file() {
        let store = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let legacy = project.path().join(LEGACY_FILE);
        fs::write(&legacy, r#"[{"authToken":"1|abc","environment":"3","filename":".env","server":"envault.test"}]"#).unwrap();

        let found = find_project(store.path(), project.path()).unwrap().unwrap();
        assert_eq!(found.source, Source::Legacy(legacy.clone()));
        assert_eq!(found.connections[0].auth_token.as_deref(), Some("1|abc"));

        migrate_legacy(store.path(), project.path(), &legacy).unwrap();

        assert!(!legacy.exists());
        let found = find_project(store.path(), project.path()).unwrap().unwrap();
        assert_eq!(found.source, Source::Central);
        assert_eq!(found.connections[0].environment, "3");
    }

    #[test]
    fn upgrades_legacy_single_object_files() {
        let project = tempfile::tempdir().unwrap();
        let legacy = project.path().join(LEGACY_FILE);
        fs::write(
            &legacy,
            r#"{"authToken":"t","appId":7,"domain":"old.test"}"#,
        )
        .unwrap();

        let connection = &load_legacy(&legacy).unwrap()[0];
        assert_eq!(
            (connection.server.as_str(), connection.environment.as_str()),
            ("old.test", "7")
        );
        assert_eq!(connection.filename(), ".env");
    }

    #[test]
    fn unconnected_folders_find_nothing() {
        let store = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        assert!(find_project(store.path(), folder.path()).unwrap().is_none());
    }
}
