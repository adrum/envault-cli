//! `envault login`: signing in to an Envault server through the browser with
//! OAuth (authorization code + PKCE, with the redirect caught on a local
//! port), so no API token is ever pasted or stored per project.
//!
//! Logins live in `credentials.json` in the config folder, readable only by
//! you, one per server. Access tokens are refreshed before they expire.

use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Url, blocking::Client};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{api, config};

const CREDENTIALS_FILE: &str = "credentials.json";
const SCOPE: &str = "cli:read";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Login {
    pub client_id: String,
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Seconds since the Unix epoch.
    pub expires_at: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Credentials {
    /// Server base URL (e.g. `https://envault.example.com`) → login.
    #[serde(default)]
    servers: BTreeMap<String, Login>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
}

#[derive(Deserialize)]
struct Registration {
    client_id: String,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn http() -> Result<Client> {
    Ok(Client::builder()
        .user_agent(concat!("envault-cli/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        .build()?)
}

fn random_token(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf)
        .map_err(|e| anyhow::anyhow!("no secure randomness available: {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

/// Explains why the server refused to register the CLI, using the OAuth error
/// it returned when there is one.
fn registration_error(status: reqwest::StatusCode, body: &str) -> String {
    #[derive(Deserialize)]
    struct OauthError {
        error: String,
        error_description: Option<String>,
    }

    match serde_json::from_str::<OauthError>(body) {
        Ok(e) if e.error == "invalid_redirect_uri" => "the server doesn't allow the CLI's sign-in \
             redirect (http://127.0.0.1). Ask its admin to add http://127.0.0.1 to \
             MCP_REDIRECT_DOMAINS, or unset it to use the defaults."
            .into(),
        Ok(e) => format!(
            "the server refused to register the CLI for sign-in: {}",
            e.error_description.unwrap_or(e.error)
        ),
        Err(_) if status == reqwest::StatusCode::NOT_FOUND => {
            "this server doesn't support `envault login` yet; it needs Envault 3.10 or later".into()
        }
        Err(_) => format!("the server refused to register the CLI for sign-in ({status})"),
    }
}

fn load(store: &Path) -> Result<Credentials> {
    config::read_private(store, CREDENTIALS_FILE)
}

/// The servers you're logged in to.
pub fn servers(store: &Path) -> Result<Vec<String>> {
    Ok(load(store)?.servers.into_keys().collect())
}

#[derive(Deserialize)]
struct SignInInfo {
    client_id: String,
    device_authorization_endpoint: String,
    token_endpoint: String,
}

#[derive(Deserialize)]
struct DeviceAuthorization {
    device_code: String,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: Option<String>,
    expires_in: u64,
    interval: Option<u64>,
}

#[derive(Deserialize)]
struct OauthErrorBody {
    error: String,
    error_description: Option<String>,
}

/// Signs in to `server` and stores the login. Servers that support it (3.11
/// and later) use the device flow: the CLI shows a code, you approve it in any
/// browser, and the CLI polls until you do. Older servers fall back to a
/// browser sign-in that redirects back to a local port.
pub fn login(store: &Path, server: &str, open_in_browser: bool) -> Result<()> {
    let base = api::base_url(server);
    let response = http()?
        .get(format!("{base}/api/v2/cli"))
        .header("Accept", "application/json")
        .send()
        .with_context(|| format!("couldn't reach {base}"))?;

    let login = if response.status().is_success() {
        let info: SignInInfo = response
            .json()
            .context("the server's sign-in details weren't understood")?;
        device_login(&base, &info, open_in_browser)?
    } else {
        loopback_login(&base, open_in_browser)?
    };

    let mut credentials = load(store)?;
    credentials.servers.insert(base, login);
    config::write_private(store, CREDENTIALS_FILE, &credentials)
}

/// Formats a device code for reading aloud and typing: `WDJBMJHT` becomes
/// `WDJB-MJHT`. Codes that already have a separator are left alone.
fn display_user_code(code: &str) -> String {
    if code.len() == 8 && code.is_ascii() && !code.contains('-') {
        format!("{}-{}", &code[..4], &code[4..])
    } else {
        code.to_string()
    }
}

fn device_login(base: &str, info: &SignInInfo, open_in_browser: bool) -> Result<Login> {
    let client = http()?;
    let device: DeviceAuthorization = client
        .post(&info.device_authorization_endpoint)
        .form(&[("client_id", info.client_id.as_str()), ("scope", SCOPE)])
        .send()
        .with_context(|| format!("couldn't reach {base}"))?
        .error_for_status()
        .context("the server refused to start a sign-in")?
        .json()?;

    let code = display_user_code(&device.user_code);
    println!("To sign in, open {}", device.verification_uri);
    println!("and enter this code:\n\n    {code}\n");
    if open_in_browser {
        if let Some(link) = &device.verification_uri_complete {
            open_browser(link);
            println!("(Opening your browser; check the code there matches.)");
        }
    }
    println!("Waiting for you to approve…");

    let mut interval = Duration::from_secs(device.interval.unwrap_or(5).max(1));
    let deadline = Instant::now() + Duration::from_secs(device.expires_in);

    loop {
        std::thread::sleep(interval);
        if Instant::now() > deadline {
            bail!("the code expired before it was approved. Run `envault login` again.");
        }

        let response = client
            .post(&info.token_endpoint)
            .form(&[
                ("grant_type", DEVICE_GRANT),
                ("client_id", info.client_id.as_str()),
                ("device_code", device.device_code.as_str()),
            ])
            .send()
            .with_context(|| format!("couldn't reach {base}"))?;

        if response.status().is_success() {
            let tokens: TokenResponse = response.json()?;
            return Ok(login_from(info.client_id.clone(), tokens));
        }

        let status = response.status();
        let error: OauthErrorBody = response
            .json()
            .with_context(|| format!("the server answered the sign-in with {status}"))?;
        match poll_outcome(&error.error) {
            PollOutcome::Wait => {}
            PollOutcome::SlowDown => interval += Duration::from_secs(5),
            PollOutcome::Fail(message) => bail!("{message}"),
            PollOutcome::Unknown => bail!(
                "sign-in didn't complete: {}",
                error.error_description.unwrap_or(error.error)
            ),
        }
    }
}

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

#[derive(Debug, PartialEq)]
enum PollOutcome {
    Wait,
    SlowDown,
    Fail(&'static str),
    Unknown,
}

/// What to do with an error from polling the token endpoint (RFC 8628 §3.5).
fn poll_outcome(error: &str) -> PollOutcome {
    match error {
        "authorization_pending" => PollOutcome::Wait,
        "slow_down" => PollOutcome::SlowDown,
        "access_denied" => PollOutcome::Fail("sign-in was cancelled in the browser."),
        "expired_token" => {
            PollOutcome::Fail("the code expired before it was approved. Run `envault login` again.")
        }
        _ => PollOutcome::Unknown,
    }
}

/// Signs in through the browser with a redirect back to a local port, for
/// servers older than 3.11.
fn loopback_login(base: &str, open_in_browser: bool) -> Result<Login> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .context("couldn't open a local port for the sign-in callback")?;
    let redirect_uri = format!(
        "http://127.0.0.1:{}/callback",
        listener.local_addr()?.port()
    );

    let host = gethostname::gethostname().to_string_lossy().into_owned();
    let response = http()?
        .post(format!("{base}/oauth/register"))
        .json(&serde_json::json!({
            "client_name": format!("Envault CLI on {host}"),
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        }))
        .send()
        .with_context(|| format!("couldn't reach {base}"))?;
    if !response.status().is_success() {
        bail!(
            "{}",
            registration_error(response.status(), &response.text().unwrap_or_default())
        );
    }
    let registration: Registration = response.json()?;

    let verifier = random_token(48)?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = random_token(24)?;

    let mut authorize = Url::parse(&format!("{base}/oauth/authorize"))?;
    authorize
        .query_pairs_mut()
        .append_pair("client_id", &registration.client_id)
        .append_pair("redirect_uri", &redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("scope", SCOPE)
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");

    if open_in_browser {
        println!("Opening your browser to sign in to {base}…");
        println!("If it doesn't open, visit:\n  {authorize}\n");
        open_browser(authorize.as_str());
    } else {
        println!(
            "Open this link in a browser on this computer to sign in to {base}:\n  {authorize}\n"
        );
    }

    let code = wait_for_code(&listener, &state)?;

    let tokens: TokenResponse = http()?
        .post(format!("{base}/oauth/token"))
        .form(&[
            ("grant_type", "authorization_code"),
            ("client_id", registration.client_id.as_str()),
            ("redirect_uri", redirect_uri.as_str()),
            ("code_verifier", verifier.as_str()),
            ("code", code.as_str()),
        ])
        .send()?
        .error_for_status()
        .context("the server refused the sign-in code")?
        .json()?;

    Ok(login_from(registration.client_id, tokens))
}

/// Forgets the login for `server`. Returns whether there was one.
pub fn logout(store: &Path, server: &str) -> Result<bool> {
    let mut credentials = load(store)?;
    let removed = credentials.servers.remove(&api::base_url(server)).is_some();
    if removed {
        config::write_private(store, CREDENTIALS_FILE, &credentials)?;
    }
    Ok(removed)
}

/// A current access token for `server`, refreshed first if it's about to expire.
pub fn access_token(store: &Path, server: &str) -> Result<String> {
    let base = api::base_url(server);
    let mut credentials = load(store)?;
    let login = credentials.servers.get(&base).cloned().with_context(|| {
        format!("you're not logged in to {base}. Run `envault login {server}`.")
    })?;

    if login.expires_at > now() + 60 {
        return Ok(login.access_token);
    }

    let refreshed = refresh(&base, &login).map_err(|_| {
        anyhow::anyhow!("your login to {base} has expired. Run `envault login {server}` again.")
    })?;
    let token = refreshed.access_token.clone();
    credentials.servers.insert(base, refreshed);
    config::write_private(store, CREDENTIALS_FILE, &credentials)?;
    Ok(token)
}

/// Refreshes the login for `server` regardless of expiry, after the server
/// rejected its access token.
pub fn force_refresh(store: &Path, server: &str) -> Result<String> {
    let base = api::base_url(server);
    let mut credentials = load(store)?;
    let login = credentials
        .servers
        .get(&base)
        .cloned()
        .context("not logged in")?;
    let refreshed = refresh(&base, &login).map_err(|_| {
        anyhow::anyhow!(
            "your login to {base} is no longer valid. Run `envault login {server}` again."
        )
    })?;
    let token = refreshed.access_token.clone();
    credentials.servers.insert(base, refreshed);
    config::write_private(store, CREDENTIALS_FILE, &credentials)?;
    Ok(token)
}

fn refresh(base: &str, login: &Login) -> Result<Login> {
    let refresh_token = login.refresh_token.as_deref().context("no refresh token")?;
    let tokens: TokenResponse = http()?
        .post(format!("{base}/oauth/token"))
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", login.client_id.as_str()),
            ("refresh_token", refresh_token),
            ("scope", SCOPE),
        ])
        .send()?
        .error_for_status()?
        .json()?;
    Ok(login_from(login.client_id.clone(), tokens))
}

fn login_from(client_id: String, tokens: TokenResponse) -> Login {
    Login {
        client_id,
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        expires_at: now() + tokens.expires_in.unwrap_or(3600),
    }
}

fn open_browser(url: &str) {
    let opened = if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(url).status()
    } else if cfg!(windows) {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .status()
    } else {
        std::process::Command::new("xdg-open").arg(url).status()
    };
    let _ = opened;
}

/// Waits for the browser to come back to the local callback and returns the
/// authorization code, after checking `state` matches.
fn wait_for_code(listener: &TcpListener, expected_state: &str) -> Result<String> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + LOGIN_TIMEOUT;

    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(result) = handle_callback(stream, expected_state)? {
                    return result;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() > deadline {
                    bail!("timed out waiting for the browser sign-in");
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// Answers one request to the local server. Returns None for requests that
/// aren't the callback (a browser asking for a favicon, say).
fn handle_callback(mut stream: TcpStream, expected_state: &str) -> Result<Option<Result<String>>> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut request_line = String::new();
    BufReader::new(&stream).read_line(&mut request_line)?;

    let path = request_line.split_whitespace().nth(1).unwrap_or("/");
    let url = Url::parse(&format!("http://127.0.0.1{path}"))?;
    if url.path() != "/callback" {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return Ok(None);
    }

    let params: BTreeMap<String, String> = url.query_pairs().into_owned().collect();
    let result = if params.get("state").map(String::as_str) != Some(expected_state) {
        Err(anyhow::anyhow!(
            "the sign-in response didn't match this login attempt; try again"
        ))
    } else if let Some(code) = params.get("code") {
        Ok(code.clone())
    } else {
        let reason = params
            .get("error_description")
            .or(params.get("error"))
            .cloned()
            .unwrap_or_else(|| "it was cancelled".into());
        Err(anyhow::anyhow!("sign-in didn't complete: {reason}"))
    };

    let (title, message) = match &result {
        Ok(_) => (
            "Signed in",
            "You're signed in to Envault. You can close this tab and return to your terminal.",
        ),
        Err(_) => (
            "Sign-in didn't complete",
            "Return to your terminal for details.",
        ),
    };
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>{title}</title><body style=\"font:16px system-ui;margin:4rem auto;max-width:28rem;text-align:center\"><h1 style=\"font-size:1.25rem\">{title}</h1><p>{message}</p>"
    );
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );

    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logins_are_stored_per_server_and_can_be_removed() {
        let store = tempfile::tempdir().unwrap();
        let mut credentials = Credentials::default();
        credentials.servers.insert(
            "https://envault.test".into(),
            Login {
                client_id: "c".into(),
                access_token: "a".into(),
                refresh_token: Some("r".into()),
                expires_at: now() + 3600,
            },
        );
        config::write_private(store.path(), CREDENTIALS_FILE, &credentials).unwrap();

        assert_eq!(servers(store.path()).unwrap(), vec!["https://envault.test"]);
        assert_eq!(access_token(store.path(), "envault.test").unwrap(), "a");
        assert!(logout(store.path(), "envault.test").unwrap());
        assert!(!logout(store.path(), "envault.test").unwrap());
        assert!(access_token(store.path(), "envault.test").is_err());
    }

    #[test]
    fn the_callback_returns_the_code_only_for_the_matching_state() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let client = std::thread::spawn(move || {
            let mut favicon = TcpStream::connect(("127.0.0.1", port)).unwrap();
            favicon
                .write_all(b"GET /favicon.ico HTTP/1.1\r\n\r\n")
                .unwrap();
            let mut callback = TcpStream::connect(("127.0.0.1", port)).unwrap();
            callback
                .write_all(b"GET /callback?code=abc123&state=s1 HTTP/1.1\r\n\r\n")
                .unwrap();
            let mut response = String::new();
            std::io::Read::read_to_string(&mut callback, &mut response).unwrap();
            response
        });

        assert_eq!(wait_for_code(&listener, "s1").unwrap(), "abc123");
        assert!(client.join().unwrap().contains("signed in"));
    }

    #[test]
    fn a_mismatched_state_is_refused() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut callback = TcpStream::connect(("127.0.0.1", port)).unwrap();
            callback
                .write_all(b"GET /callback?code=abc123&state=evil HTTP/1.1\r\n\r\n")
                .unwrap();
        });

        assert!(wait_for_code(&listener, "s1").is_err());
    }
}

#[cfg(test)]
mod registration_error_tests {
    use super::{PollOutcome, display_user_code, poll_outcome, registration_error};
    use reqwest::StatusCode;

    #[test]
    fn formats_device_codes_for_typing() {
        assert_eq!(display_user_code("WDJBMJHT"), "WDJB-MJHT");
        assert_eq!(display_user_code("WDJB-MJHT"), "WDJB-MJHT");
        assert_eq!(display_user_code("ABC123"), "ABC123");
    }

    #[test]
    fn follows_the_device_flow_polling_rules() {
        assert_eq!(poll_outcome("authorization_pending"), PollOutcome::Wait);
        assert_eq!(poll_outcome("slow_down"), PollOutcome::SlowDown);
        assert!(matches!(
            poll_outcome("access_denied"),
            PollOutcome::Fail(_)
        ));
        assert!(matches!(
            poll_outcome("expired_token"),
            PollOutcome::Fail(_)
        ));
        assert_eq!(poll_outcome("invalid_client"), PollOutcome::Unknown);
    }

    #[test]
    fn explains_a_refused_redirect() {
        let body = r#"{"error":"invalid_redirect_uri","error_description":"redirect_uris.0 is not a permitted redirect domain."}"#;
        assert!(registration_error(StatusCode::BAD_REQUEST, body).contains("MCP_REDIRECT_DOMAINS"));
    }

    #[test]
    fn passes_through_other_oauth_errors_and_spots_old_servers() {
        let body = r#"{"error":"invalid_client_metadata","error_description":"nope"}"#;
        assert!(registration_error(StatusCode::BAD_REQUEST, body).ends_with("nope"));
        assert!(registration_error(StatusCode::NOT_FOUND, "<html>").contains("3.10"));
    }
}
