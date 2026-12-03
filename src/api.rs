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
