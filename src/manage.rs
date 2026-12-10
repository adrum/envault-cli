//! Commands that look at and change apps on an Envault server, for people,
//! scripts and AI agents. None of them print a secret value, and none need
//! the current folder to be linked: `--server`, `--app` and `--env` say what
//! to act on, falling back to the folder's link and then your current server.
//!
//! Changes need a login approved with "Also allow changes" (the cli:write
//! scope), and follow the same permissions as the web app.

use std::{
    collections::HashMap,
    fs,
    io::{self, IsTerminal, Read},
    path::Path,
    process::ExitCode,
};

use anyhow::{Context, Result, bail};
use clap::Args;
use reqwest::Method;
use serde_json::{Value, json};

use crate::{api, config, envfile};

/// Which server, app and environment a command acts on.
#[derive(Args, Clone, Default, Debug)]
pub struct Scope {
    /// The Envault server (defaults to the folder's link, then your current server)
    #[arg(long, env = "ENVAULT_SERVER")]
    pub server: Option<String>,
    /// The app, by id or slug (defaults to the folder's link)
    #[arg(long, env = "ENVAULT_APP")]
    pub app: Option<String>,
    /// The environment, by slug or id (defaults to the folder's link)
    #[arg(short, long, env = "ENVAULT_ENV")]
    pub env: Option<String>,
    /// Print the server's JSON answer instead of a summary (never includes values)
    #[arg(long)]
    pub json: bool,
}

struct Resolved {
    server: String,
    app: Option<String>,
    env: Option<String>,
}

impl Resolved {
    fn app(&self) -> Result<&str> {
        self.app
            .as_deref()
            .context("which app? Pass --app (see `envault apps`), or run this in a linked folder.")
    }

    fn env(&self) -> Result<&str> {
        self.env.as_deref().context(
            "which environment? Pass --env (see `envault envs --app <app>`), or run this in a linked folder.",
        )
    }

    fn env_path(&self) -> Result<String> {
        Ok(format!(
            "apps/{}/environments/{}",
            api::segment(self.app()?),
            api::segment(self.env()?)
        ))
    }
}

fn resolve(store: &Path, dir: &Path, scope: &Scope) -> Result<Resolved> {
    let linked = config::find_project(store, dir)
        .ok()
        .flatten()
        .and_then(|project| {
            config::find(
                &project.connections,
                scope.server.as_deref().map(api::base_url).as_deref(),
                scope.app.as_deref(),
            )
            .or_else(|| config::find(&project.connections, None, None))
        });

    let server = match (&scope.server, &linked) {
        (Some(server), _) => api::base_url(server),
        (None, Some(link)) => link.server.clone(),
        (None, None) => super::default_server(store, None)?,
    };
    let same_server = linked.as_ref().is_some_and(|l| l.server == server);
    let app = scope.app.clone().or_else(|| {
        linked
            .as_ref()
            .filter(|_| same_server)
            .map(|l| l.environment.clone())
    });
    let env = scope.env.clone().or_else(|| {
        linked
            .as_ref()
            .filter(|l| same_server && Some(&l.environment) == app.as_ref())
            .and_then(|l| l.env.clone())
    });

    Ok(Resolved { server, app, env })
}

fn print_json(value: &Value) -> Result<ExitCode> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(ExitCode::SUCCESS)
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn list(keys: &[String]) -> String {
    if keys.is_empty() {
        "none".into()
    } else {
        keys.join(", ")
    }
}

/// When the server queued a write for approval instead of applying it, says
/// so (with where to review it) and returns true.
fn report_queued(answer: &Value) -> bool {
    if answer.get("queued").and_then(Value::as_bool) != Some(true) {
        return false;
    }
    let proposal = &answer["proposal"];
    let changes = proposal["changes"].as_u64().unwrap_or(0);
    println!(
        "Queued for approval in proposal #{} ({changes} {} waiting). Nothing changes until someone approves it:\n  {}",
        proposal["id"],
        if changes == 1 { "change" } else { "changes" },
        str_of(proposal, "url")
    );
    println!(
        "Run `envault proposals --wait {}` to wait for the review.",
        proposal["id"]
    );
    true
}

/// `envault proposals`: proposals you can see, newest first.
pub fn proposals(store: &Path, dir: &Path, scope: &Scope, pending: bool) -> Result<ExitCode> {
    let target = resolve(store, dir, scope)?;
    let mut path = String::from("proposals?");
    if pending {
        path.push_str("pending=1&");
    }
    if let Some(app) = &scope.app {
        path.push_str(&format!("app={}&", api::segment(app)));
        if let Some(env) = &scope.env {
            path.push_str(&format!("env={}", api::segment(env)));
        }
    }
    let answer = api::request_v2(store, &target.server, Method::GET, &path, None)?;
    if scope.json {
        return print_json(&answer);
    }

    let proposals = answer["proposals"].as_array().cloned().unwrap_or_default();
    if proposals.is_empty() {
        println!("No proposals.");
    }
    for proposal in proposals {
        let keys: Vec<String> = proposal["changes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| format!("{} ({})", str_of(c, "key"), str_of(c, "status")))
            .collect();
        println!(
            "#{}  {} ({})  {}  by {}",
            proposal["id"],
            str_of(&proposal, "app"),
            str_of(&proposal, "environment"),
            str_of(&proposal, "status").replace('_', " "),
            proposal["proposed_by"].as_str().unwrap_or("someone")
        );
        println!("    {}", keys.join(", "));
    }
    Ok(ExitCode::SUCCESS)
}

/// `envault proposals --wait ID`: polls until the proposal is reviewed or
/// expires, then reports what happened to each change. Exits 0 if anything
/// was approved, 1 if not.
pub fn wait_for_proposal(store: &Path, dir: &Path, scope: &Scope, id: u64) -> Result<ExitCode> {
    let target = resolve(store, dir, scope)?;
    let path = format!("proposals/{id}");
    let mut told = false;

    let proposal = loop {
        let answer = api::request_v2(store, &target.server, Method::GET, &path, None)?;
        let proposal = answer["proposal"].clone();
        if str_of(&proposal, "status") != "pending" {
            break proposal;
        }
        if !told && !scope.json {
            println!(
                "Waiting for proposal #{id} to be reviewed at {}",
                str_of(&proposal, "url")
            );
            told = true;
        }
        std::thread::sleep(std::time::Duration::from_secs(5));
    };

    let status = str_of(&proposal, "status").to_string();
    if scope.json {
        let _ = print_json(&json!({ "proposal": proposal }))?;
    } else {
        let by = proposal["reviewed_by"].as_str().unwrap_or("someone");
        println!(
            "Proposal #{id} was {}{}.",
            status.replace('_', " "),
            if status == "expired" {
                String::new()
            } else {
                format!(" by {by}")
            }
        );
        if let Some(note) = proposal["review_note"].as_str() {
            println!("Note: {note}");
        }
        for change in proposal["changes"].as_array().into_iter().flatten() {
            println!("  {}: {}", str_of(change, "key"), str_of(change, "status"));
        }
    }
    Ok(if status == "approved" || status == "partially_approved" {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// `envault apps`: the apps you can see and their environments.
pub fn apps(store: &Path, dir: &Path, scope: &Scope) -> Result<ExitCode> {
    let target = resolve(store, dir, scope)?;
    let answer = api::request_v2(store, &target.server, Method::GET, "apps", None)?;
    if scope.json {
        return print_json(&answer);
    }

    let apps = answer
        .get("apps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if apps.is_empty() {
        println!("You can't see any apps on {}.", target.server);
    }
    for app in apps {
        let environments: Vec<&str> = app
            .get("environments")
            .and_then(Value::as_array)
            .map(|envs| envs.iter().map(|e| str_of(e, "slug")).collect())
            .unwrap_or_default();
        println!(
            "{}  (--app {})  environments: {}",
            str_of(&app, "name"),
            str_of(&app, "slug"),
            if environments.is_empty() {
                "none".into()
            } else {
                environments.join(", ")
            }
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// `envault envs`: one app's environments.
pub fn envs(store: &Path, dir: &Path, scope: &Scope) -> Result<ExitCode> {
    let target = resolve(store, dir, scope)?;
    let wanted = target.app()?;
    let answer = api::request_v2(store, &target.server, Method::GET, "apps", None)?;
    let app = answer
        .get("apps")
        .and_then(Value::as_array)
        .and_then(|apps| {
            apps.iter()
                .find(|a| {
                    a.get("id")
                        .and_then(Value::as_u64)
                        .map(|id| id.to_string())
                        .as_deref()
                        == Some(wanted)
                        || str_of(a, "slug") == wanted
                        || str_of(a, "name").eq_ignore_ascii_case(wanted)
                })
                .cloned()
        })
        .with_context(|| format!("you can't see an app called {wanted:?}. Run `envault apps`."))?;

    if scope.json {
        return print_json(&app);
    }

    println!("{}:", str_of(&app, "name"));
    for env in app
        .get("environments")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let local = if env.get("is_local").and_then(Value::as_bool) == Some(true) {
            ", local"
        } else {
            ""
        };
        println!(
            "  {}  ({}{local})  --env {}",
            str_of(env, "label"),
            env.get("type").and_then(Value::as_str).unwrap_or("no type"),
            str_of(env, "slug")
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// `envault envs types`: the types an environment can be created with.
pub fn env_types(store: &Path, dir: &Path, scope: &Scope) -> Result<ExitCode> {
    let target = resolve(store, dir, scope)?;
    let answer = api::request_v2(
        store,
        &target.server,
        Method::GET,
        "environment-types",
        None,
    )?;
    if scope.json {
        return print_json(&answer);
    }
    for kind in answer
        .get("environment_types")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let local = if kind.get("is_local").and_then(Value::as_bool) == Some(true) {
            "  (local: push allowed)"
        } else {
            ""
        };
        println!("{}{local}", str_of(kind, "name"));
    }
    Ok(ExitCode::SUCCESS)
}

/// `envault envs create`: adds an environment to an app.
pub fn env_create(
    store: &Path,
    dir: &Path,
    scope: &Scope,
    kind: &str,
    label: Option<&str>,
) -> Result<ExitCode> {
    let target = resolve(store, dir, scope)?;
    let answer = api::request_v2(
        store,
        &target.server,
        Method::POST,
        &format!("apps/{}/environments", api::segment(target.app()?)),
        Some(&json!({ "type": kind, "label": label })),
    )?;
    if scope.json {
        return print_json(&answer);
    }
    let env = &answer["environment"];
    println!(
        "Created the {} environment (--env {}). It's empty: add variables with `envault import`, `envault generate` or `envault set`.",
        str_of(env, "label"),
        str_of(env, "slug")
    );
    Ok(ExitCode::SUCCESS)
}

/// `envault vars`: an environment's keys, never their values.
pub fn vars(store: &Path, dir: &Path, scope: &Scope) -> Result<ExitCode> {
    let target = resolve(store, dir, scope)?;
    let answer = api::request_v2(
        store,
        &target.server,
        Method::GET,
        &format!("{}/keys", target.env_path()?),
        None,
    )?;
    if scope.json {
        return print_json(&answer);
    }

    println!(
        "{} ({}):",
        str_of(&answer["app"], "name"),
        str_of(&answer["environment"], "label")
    );
    for variable in answer
        .get("variables")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let mut notes = Vec::new();
        if variable.get("commented").and_then(Value::as_bool) == Some(true) {
            notes.push("commented out".to_string());
        }
        if variable.get("empty").and_then(Value::as_bool) == Some(true) {
            notes.push("empty".into());
        }
        if variable.get("needs_rotation").and_then(Value::as_bool) == Some(true) {
            notes.push("needs rotation".into());
        }
        if let Some(generator) = variable.get("generator").filter(|g| !g.is_null()) {
            let label = str_of(generator, "label");
            notes.push(format!(
                "Envault can generate: {}",
                label.strip_prefix("Generate ").unwrap_or(label)
            ));
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!("  ({})", notes.join(", "))
        };
        println!("  {}{notes}", str_of(variable, "key"));
    }
    Ok(ExitCode::SUCCESS)
}

/// Reads a value to save: from stdin when it's piped (one trailing newline
/// removed), otherwise from a prompt that doesn't echo. Never from the
/// command line, where it would land in shell history and agent transcripts.
fn read_value(key: &str) -> Result<String> {
    if io::stdin().is_terminal() {
        return rpassword::prompt_password(format!("Value for {key} (hidden): "))
            .context("couldn't read the value");
    }
    let mut value = String::new();
    io::stdin()
        .read_to_string(&mut value)
        .context("couldn't read the value from stdin")?;
    if value.ends_with('\n') {
        value.pop();
        if value.ends_with('\r') {
            value.pop();
        }
    }
    Ok(value)
}

/// `envault set KEY`: saves one value, read from stdin or a hidden prompt.
pub fn set(store: &Path, dir: &Path, scope: &Scope, key: &str, create: bool) -> Result<ExitCode> {
    let target = resolve(store, dir, scope)?;
    let path = format!("{}/variables/{}", target.env_path()?, api::segment(key));

    if create {
        let listing = api::request_v2(
            store,
            &target.server,
            Method::GET,
            &format!("{}/keys", target.env_path()?),
            None,
        )?;
        let keys: Vec<&str> = listing["variables"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| str_of(v, "key"))
            .collect();
        let similar = similar_keys(key, keys.iter().copied());
        if !similar.is_empty() && !keys.contains(&key) {
            eprintln!(
                "Note: {key} is new, but looks like {}. Check the name if you meant to update that.",
                similar.join(" or ")
            );
        }
    }

    let value = read_value(key)?;
    let answer = api::request_v2(
        store,
        &target.server,
        Method::PUT,
        &path,
        Some(&json!({ "value": value, "create": create })),
    )?;
    if scope.json {
        return print_json(&answer);
    }
    if report_queued(&answer) {
        return Ok(ExitCode::SUCCESS);
    }
    let verb = if answer.get("created").and_then(Value::as_bool) == Some(true) {
        "Created"
    } else {
        "Saved"
    };
    println!("{verb} {key} in {} ({}).", target.app()?, target.env()?);
    Ok(ExitCode::SUCCESS)
}

/// `envault test KEY`: whether a variable holds the value read from stdin or
/// a hidden prompt. Only its SHA-256 leaves this computer; the server compares
/// keyed fingerprints in constant time and answers match, no match, missing
/// or empty. Exits 0 on a match, 1 on no match, 2 when missing or empty and 3
/// on an error such as hitting the rate limit.
pub fn test(store: &Path, dir: &Path, scope: &Scope, key: &str) -> Result<ExitCode> {
    // Errors exit 3, so scripts can tell them from "no match" (1).
    test_value(store, dir, scope, key).or_else(|error| {
        eprintln!("\x1b[31mError:\x1b[0m {error:#}");
        Ok(ExitCode::from(3))
    })
}

fn test_value(store: &Path, dir: &Path, scope: &Scope, key: &str) -> Result<ExitCode> {
    use sha2::{Digest, Sha256};

    let target = resolve(store, dir, scope)?;
    let path = format!(
        "{}/variables/{}/test",
        target.env_path()?,
        api::segment(key)
    );
    let expected = read_value(key)?;
    let digest = format!("{:x}", Sha256::digest(expected.as_bytes()));
    drop(expected);

    let answer = api::request_v2(
        store,
        &target.server,
        Method::POST,
        &path,
        Some(&json!({ "sha256": digest })),
    )?;
    let result = str_of(&answer, "result").to_string();
    if scope.json {
        let _ = print_json(&answer)?;
    } else {
        println!("{}", result.replace('_', " "));
    }
    Ok(match result.as_str() {
        "match" => ExitCode::SUCCESS,
        "no_match" => ExitCode::from(1),
        "missing" | "empty" => ExitCode::from(2),
        other => bail!("unexpected answer from the server: {other}"),
    })
}

/// Edit distance between two keys, ignoring case, for the typo warning.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.to_ascii_uppercase().chars().collect();
    let b: Vec<char> = b.to_ascii_uppercase().chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut current = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            current.push(
                (previous[j] + cost)
                    .min(previous[j + 1] + 1)
                    .min(current[j] + 1),
            );
        }
        previous = current;
    }
    previous[b.len()]
}

/// Existing keys a new key looks like a typo of: the same letters in another
/// case, or one or two edits away for keys long enough to tell apart.
fn similar_keys<'a>(new: &str, existing: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    existing
        .into_iter()
        .filter(|key| *key != new)
        .filter(|key| key.eq_ignore_ascii_case(new) || (new.len() >= 6 && distance(key, new) <= 2))
        .collect()
}

/// `envault generate KEY...`: the server generates and saves new values; they
/// are never sent to the CLI.
pub fn generate(
    store: &Path,
    dir: &Path,
    scope: &Scope,
    keys: &[String],
    create: bool,
) -> Result<ExitCode> {
    let target = resolve(store, dir, scope)?;
    let answer = api::request_v2(
        store,
        &target.server,
        Method::POST,
        &format!("{}/generate", target.env_path()?),
        Some(&json!({ "keys": keys, "create": create })),
    )?;
    if scope.json {
        return print_json(&answer);
    }
    if report_queued(&answer) {
        return Ok(ExitCode::SUCCESS);
    }
    for saved in answer
        .get("saved")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let created = if saved.get("created").and_then(Value::as_bool) == Some(true) {
            " (new variable)"
        } else {
            ""
        };
        let generator = str_of(saved, "generator");
        println!(
            "Generated {} ({}){created}.",
            str_of(saved, "key"),
            generator.strip_prefix("Generate ").unwrap_or(generator)
        );
    }
    println!(
        "The values were saved in Envault and not shown. Run `envault pull` where you need them."
    );
    Ok(ExitCode::SUCCESS)
}

/// The non-empty keys of a .env-style file, in order, with their values.
fn read_env_file(path: &Path) -> Result<Vec<(String, String)>> {
    let content =
        fs::read_to_string(path).with_context(|| format!("couldn't read {}", path.display()))?;
    Ok(envfile::parse(&content)
        .into_iter()
        .filter(|entry| !entry.key.is_empty())
        .map(|entry| (entry.key, entry.value))
        .collect())
}

/// `envault import FILE`: adds the keys an environment is missing from a
/// template such as .env.example; existing variables are left alone.
pub fn import(
    store: &Path,
    dir: &Path,
    scope: &Scope,
    file: &Path,
    generate: bool,
) -> Result<ExitCode> {
    let target = resolve(store, dir, scope)?;
    let path = format!("{}/import", target.env_path()?);
    let variables: serde_json::Map<String, Value> = read_env_file(file)?
        .into_iter()
        .map(|(key, value)| (key, Value::String(value)))
        .collect();
    if variables.is_empty() {
        bail!("{} has no variables to import.", file.display());
    }

    let answer = api::request_v2(
        store,
        &target.server,
        Method::POST,
        &path,
        Some(&json!({ "variables": variables, "generate": generate })),
    )?;
    if scope.json {
        return print_json(&answer);
    }
    if report_queued(&answer) {
        println!("  to add: {}", list(&strings(&answer, "created")));
        if generate {
            println!("  to generate: {}", list(&strings(&answer, "generated")));
        }
        println!(
            "  already there, unchanged: {}",
            list(&strings(&answer, "skipped"))
        );
        return Ok(ExitCode::SUCCESS);
    }
    println!(
        "Imported {} into {} ({}):",
        file.display(),
        target.app()?,
        target.env()?
    );
    println!(
        "  added with the file's value: {}",
        list(&strings(&answer, "created"))
    );
    if generate {
        println!(
            "  generated by Envault:       {}",
            list(&strings(&answer, "generated"))
        );
    }
    println!(
        "  already there, unchanged:   {}",
        list(&strings(&answer, "skipped"))
    );
    Ok(ExitCode::SUCCESS)
}

/// `envault push`: sends changed and new keys from a local .env to a local
/// development environment, after showing which keys will change.
pub fn push(store: &Path, dir: &Path, scope: &Scope, file: &Path, force: bool) -> Result<ExitCode> {
    let target = resolve(store, dir, scope)?;
    let env_path = target.env_path()?;
    let local = read_env_file(file)?;

    let current = api::request_v2(
        store,
        &target.server,
        Method::GET,
        &format!("{env_path}/variables"),
        None,
    )?;
    if current["environment"]["is_local"].as_bool() != Some(true) {
        bail!(
            "{} isn't a local development environment, so a .env can't be pushed to it. Use `envault set` or `envault import` instead, or ask an admin to mark its type as local development.",
            str_of(&current["environment"], "label")
        );
    }

    let remote: HashMap<&str, &str> = current
        .get("variables")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|v| (str_of(v, "key"), str_of(v, "value")))
        .collect();

    let mut changed = Vec::new();
    let mut added = Vec::new();
    let mut payload = serde_json::Map::new();
    for (key, value) in &local {
        match remote.get(key.as_str()) {
            Some(existing) if *existing == value => continue,
            Some(_) => changed.push(key.clone()),
            None => added.push(key.clone()),
        }
        payload.insert(key.clone(), Value::String(value.clone()));
    }

    if payload.is_empty() {
        if scope.json {
            return print_json(&json!({ "updated": [], "created": [] }));
        }
        println!("{} matches Envault; nothing to push.", file.display());
        return Ok(ExitCode::SUCCESS);
    }

    if !scope.json {
        println!(
            "Pushing {} to {} ({}):",
            file.display(),
            target.app()?,
            target.env()?
        );
        println!("  change: {}", list(&changed));
        println!("  add:    {}", list(&added));
    }
    if !force && !super::confirm("Push these?")? {
        bail!("nothing was pushed");
    }

    let answer = api::request_v2(
        store,
        &target.server,
        Method::POST,
        &format!("{env_path}/push"),
        Some(&json!({ "variables": payload })),
    )?;
    if scope.json {
        return print_json(&answer);
    }
    if report_queued(&answer) {
        return Ok(ExitCode::SUCCESS);
    }
    println!(
        "Pushed: {} changed, {} added.",
        strings(&answer, "updated").len(),
        strings(&answer, "created").len()
    );
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spots_keys_that_look_like_typos() {
        let existing = ["DB_PASSWORD", "APP_KEY", "MIDSCALE_DEVICE_REGISTRATION"];
        assert_eq!(similar_keys("DB_PASWORD", existing), ["DB_PASSWORD"]);
        assert_eq!(similar_keys("db_password", existing), ["DB_PASSWORD"]);
        assert_eq!(
            similar_keys("MIDSCALE_DEVICE_REGISTRATON", existing),
            ["MIDSCALE_DEVICE_REGISTRATION"]
        );
        assert_eq!(similar_keys("APP_KEX", existing), ["APP_KEY"]);
        assert!(
            similar_keys("KEX", ["KEY"]).is_empty(),
            "very short keys only match in another case"
        );
        assert!(similar_keys("STRIPE_SECRET", existing).is_empty());
    }
}
