//! The Envault server's CLI endpoints.

use anyhow::{Context, Result, bail};
use reqwest::blocking::Client;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Variable {
    pub key: String,
    pub latest_version: Option<Version>,
}

#[derive(Debug, Deserialize)]
pub struct Version {
    pub value: String,
}

#[derive(Debug, Deserialize)]
pub struct Environment {
    pub label: String,
    pub slug: String,
}

#[derive(Debug, Deserialize)]
pub struct App {
    pub name: String,
    #[serde(default)]
    pub variables: Vec<Variable>,
    /// Present on pulls from servers that scope them to one environment.
    pub environment: Option<Environment>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Setup {
    pub auth_token: String,
    pub app: App,
    pub environment: Option<Environment>,
}

impl App {
    /// The app's variables as key → value in the server's order, with
    /// quoting removed.
    pub fn values(&self) -> Vec<(String, String)> {
        self.variables
            .iter()
            .filter(|v| !v.key.is_empty())
            .map(|v| {
                (
                    v.key.clone(),
                    crate::envfile::parse_value(
                        v.latest_version.as_ref().map_or("", |l| l.value.as_str()),
                    ),
                )
            })
            .collect()
    }
}

/// `envault.test` and `https://envault.test` both mean the same server;
/// `http://` is kept for local servers that don't use HTTPS.
pub fn base_url(server: &str) -> String {
    let server = server.trim_end_matches('/');
    if server.contains("://") {
        server.to_string()
    } else {
        format!("https://{server}")
    }
}

fn client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent(concat!("envault-cli/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

/// Exchanges a one-time setup token from the app page for an API token.
pub fn setup(server: &str, app: &str, token: &str) -> Result<Setup> {
    let response = client()?
        .post(format!(
            "{}/api/v1/apps/{app}/setup/{token}",
            base_url(server)
        ))
        .header("Accept", "application/json")
        .send()
        .with_context(|| format!("couldn't reach {}", base_url(server)))?;

    match response.status().as_u16() {
        200 => response
            .json()
            .context("unexpected response from the server"),
        401 | 404 => bail!(
            "that setup token is invalid or expired (they last 10 minutes). Copy a fresh setup command from the app's page in Envault."
        ),
        403 => bail!("your account can't access that app."),
        status => bail!("the server answered {status} to setup."),
    }
}

/// The variables of the environment the connection is set up for, or of
/// `environment` (id or slug) when given.
pub fn pull(server: &str, app: &str, auth_token: &str, environment: Option<&str>) -> Result<App> {
    let mut request = client()?
        .post(format!("{}/api/v1/apps/{app}/update", base_url(server)))
        .bearer_auth(auth_token)
        .header("Accept", "application/json");

    if let Some(environment) = environment {
        request = request.query(&[("environment", environment)]);
    }

    let response = request
        .send()
        .with_context(|| format!("couldn't reach {}", base_url(server)))?;

    match response.status().as_u16() {
        200 => response
            .json()
            .context("unexpected response from the server"),
        401 => bail!(
            "this project's Envault token is no longer valid. Set the project up again with the command on the app's page."
        ),
        403 => bail!("your account no longer has access to this app."),
        404 if environment.is_some() => bail!(
            "this app has no environment named {:?}.",
            environment.unwrap_or_default()
        ),
        status => bail!("the server answered {status} to the pull."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_defaults_to_https_and_keeps_explicit_schemes() {
        assert_eq!(base_url("envault.test"), "https://envault.test");
        assert_eq!(base_url("https://envault.test/"), "https://envault.test");
        assert_eq!(base_url("http://localhost:8000"), "http://localhost:8000");
    }
}

/// An app you can see, from `GET /api/v2/apps`.
#[derive(Debug, Deserialize)]
pub struct ListedApp {
    pub id: u64,
    pub name: String,
    pub slug: String,
    pub environments: Vec<Environment>,
}

#[derive(Debug, Deserialize)]
struct AppList {
    apps: Vec<ListedApp>,
}

#[derive(Debug, Deserialize)]
pub struct User {
    pub name: String,
    pub email: String,
    /// Whether the login was approved with "Also allow changes".
    #[serde(default)]
    pub can_write: bool,
    /// "read", "propose" (changes wait for approval) or "direct".
    #[serde(default)]
    pub write_access: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct NamedApp {
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct KeyValue {
    pub key: String,
    pub value: String,
}

/// One environment's values, from `GET /api/v2/apps/{app}/environments/{env}/variables`.
#[derive(Debug, Deserialize)]
pub struct EnvironmentValues {
    pub app: NamedApp,
    pub environment: Environment,
    pub variables: Vec<KeyValue>,
}

impl EnvironmentValues {
    pub fn values(&self) -> Vec<(String, String)> {
        self.variables
            .iter()
            .map(|v| (v.key.clone(), v.value.clone()))
            .collect()
    }
}

/// GETs a v2 endpoint with your `envault login` for the server, refreshing
/// the login once if the server rejects it.
fn get_v2<T: serde::de::DeserializeOwned>(
    store: &std::path::Path,
    server: &str,
    path: &str,
) -> Result<T> {
    let url = format!("{}/api/v2/{path}", base_url(server));
    let send = |token: &str| {
        client()?
            .get(&url)
            .bearer_auth(token)
            .header("Accept", "application/json")
            .send()
            .with_context(|| format!("couldn't reach {}", base_url(server)))
    };

    let mut response = send(&crate::auth::access_token(store, server)?)?;
    if response.status().as_u16() == 401 {
        response = send(&crate::auth::force_refresh(store, server)?)?;
    }

    match response.status().as_u16() {
        200 => response
            .json()
            .context("unexpected response from the server"),
        401 => bail!(
            "your login to {} is no longer valid. Run `envault login {server}` again.",
            base_url(server)
        ),
        403 => bail!(
            "your account can't read that (or this login was approved without access to values)."
        ),
        404 => bail!("that app or environment doesn't exist, or you can't see it."),
        status => bail!("the server answered {status}."),
    }
}

pub fn user(store: &std::path::Path, server: &str) -> Result<User> {
    get_v2(store, server, "user")
}

pub fn apps(store: &std::path::Path, server: &str) -> Result<Vec<ListedApp>> {
    Ok(get_v2::<AppList>(store, server, "apps")?.apps)
}

pub fn environment_values(
    store: &std::path::Path,
    server: &str,
    app: &str,
    environment: &str,
) -> Result<EnvironmentValues> {
    let encode = |s: &str| {
        s.replace('%', "%25")
            .replace('/', "%2F")
            .replace('?', "%3F")
            .replace('#', "%23")
    };
    get_v2(
        store,
        server,
        &format!(
            "apps/{}/environments/{}/variables",
            encode(app),
            encode(environment)
        ),
    )
}

/// Encodes an app, environment or key for a URL path segment.
pub fn segment(s: &str) -> String {
    s.replace('%', "%25")
        .replace('/', "%2F")
        .replace('?', "%3F")
        .replace('#', "%23")
        .replace(' ', "%20")
}

/// Sends a v2 request with your `envault login` for the server, refreshing
/// the login once if the server rejects it, and returns the JSON answer.
/// Errors carry the server's own message, and point to `envault login` when
/// the login wasn't allowed to make changes.
pub fn request_v2(
    store: &std::path::Path,
    server: &str,
    method: reqwest::Method,
    path: &str,
    body: Option<&serde_json::Value>,
) -> Result<serde_json::Value> {
    let url = format!("{}/api/v2/{path}", base_url(server));
    let send = |token: &str| {
        let mut request = client()?
            .request(method.clone(), &url)
            .bearer_auth(token)
            .header("Accept", "application/json");
        if let Some(body) = body {
            request = request.json(body);
        }
        request
            .send()
            .with_context(|| format!("couldn't reach {}", base_url(server)))
    };

    let mut response = send(&crate::auth::access_token(store, server)?)?;
    if response.status().as_u16() == 401 {
        response = send(&crate::auth::force_refresh(store, server)?)?;
    }

    let status = response.status().as_u16();
    let json: serde_json::Value = response.json().unwrap_or(serde_json::Value::Null);
    if (200..300).contains(&status) {
        return Ok(json);
    }

    let message = json
        .get("message")
        .and_then(|m| m.as_str())
        .filter(|m| !m.is_empty())
        .map(str::to_string);
    match (status, message) {
        (401, _) => bail!(
            "your login to {} is no longer valid. Run `envault login {server}` again.",
            base_url(server)
        ),
        (403, Some(m)) if m.contains("scope") => bail!(
            "this login can only read. Run `envault login {server}` again and tick \"Also allow changes\" when you approve it."
        ),
        (403, Some(m)) if m != "This action is unauthorized." => bail!("{m}"),
        (403, _) => bail!("your account isn't allowed to do that in this app."),
        (404, Some(m)) if m.starts_with("The route ") => bail!(
            "{} doesn't support this yet{}. Update the Envault server to the latest release.",
            base_url(server),
            server_version(server)
                .map(|v| format!(" (it runs Envault {v})"))
                .unwrap_or_default()
        ),
        (404, Some(m))
            if !m.contains("could not be found") && !m.starts_with("No query results") =>
        {
            bail!("{m}")
        }
        (404, _) => bail!("that app or environment doesn't exist, or you can't see it."),
        (_, Some(m)) => bail!("{m}"),
        (status, None) => bail!("the server answered {status}."),
    }
}

/// The Envault release a server runs, from its public sign-in details, when
/// it says (3.12 and later).
pub fn server_version(server: &str) -> Option<String> {
    let answer: serde_json::Value = client()
        .ok()?
        .get(format!("{}/api/v2/cli", base_url(server)))
        .header("Accept", "application/json")
        .send()
        .ok()?
        .json()
        .ok()?;
    answer["server_version"].as_str().map(str::to_string)
}
