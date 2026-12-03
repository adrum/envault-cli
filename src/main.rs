//! Envault CLI: sync a project's `.env` with Envault, or run a command with
//! the variables injected so they never touch disk.

mod api;
mod auth;
mod config;
mod envfile;
mod update;

use std::{
    collections::HashMap,
    fs,
    io::{self, BufRead, IsTerminal, Write},
    path::{Path, PathBuf},
    process::{Command as Process, ExitCode},
};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "envault",
    version,
    about = "Sync your .env file with Envault.",
    args_conflicts_with_subcommands = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Set up with a setup command copied from an app's page: `envault <server> <app> <token>`.
    #[arg(hide = true, num_args = 0..=3)]
    legacy: Vec<String>,

    #[command(flatten)]
    sync: SyncFlags,
}

#[derive(Subcommand)]
enum Command {
    /// Sign in to an Envault server in your browser.
    Login {
        /// The Envault server, e.g. envault.example.com
        server: String,
        /// Print the sign-in link instead of opening a browser
        #[arg(long)]
        no_browser: bool,
    },
    /// Forget your login to a server.
    Logout {
        /// The server to log out of (defaults to your only login)
        server: Option<String>,
    },
    /// Connect this project to an app and environment, then sync.
    Link {
        /// The server (defaults to your only login)
        #[arg(long)]
        server: Option<String>,
        /// The app, by id, slug or name (asks when omitted)
        #[arg(long)]
        app: Option<String>,
        /// The environment, by slug or id (asks when omitted)
        #[arg(short, long)]
        env: Option<String>,
        #[command(flatten)]
        sync: SyncFlags,
    },
    /// Update the .env file with the latest values (the default command).
    Pull {
        #[command(flatten)]
        target: Target,
        #[command(flatten)]
        sync: SyncFlags,
    },
    /// Run a command with the app's variables set, without writing them to disk.
    Run {
        #[command(flatten)]
        target: Target,
        /// The command to run, after `--`, e.g. `envault run -- php artisan migrate`
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Connect this project with a one-time setup token from an app's page, then sync.
    Setup {
        /// The Envault server, e.g. envault.example.com
        server: String,
        /// The app id
        app: String,
        /// The one-time setup token (valid for 10 minutes)
        token: String,
        #[command(flatten)]
        sync: SyncFlags,
    },
    /// Update the Envault CLI to the latest release.
    SelfUpdate,
}

#[derive(Args, Clone, Default)]
struct SyncFlags {
    /// Add variables that are missing from the .env file (asks first unless --force)
    #[arg(short, long)]
    constructive: bool,
    /// Name of the .env file
    #[arg(long)]
    filename: Option<String>,
    /// Answer yes to every prompt
    #[arg(long)]
    force: bool,
}

#[derive(Args, Clone, Default)]
struct Target {
    /// Environment to use (slug or id) instead of the linked one
    #[arg(short, long, env = "ENVAULT_ENV")]
    env: Option<String>,
    /// Pick a connection by server when the project has several
    #[arg(long)]
    server: Option<String>,
    /// Pick a connection by app id when the project has several
    #[arg(long)]
    app: Option<String>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let checker = match cli.command {
        Some(Command::SelfUpdate) => None,
        _ => update::notify_and_refresh(),
    };

    let result = run(cli);

    // Give a background update check a moment to save, without delaying exit.
    if let Some(handle) = checker {
        if handle.is_finished() {
            let _ = handle.join();
        }
    }

    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("\x1b[31mError:\x1b[0m {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    let cwd = std::env::current_dir()?;
    let dir = cwd.canonicalize().unwrap_or(cwd);
    let store = config::store_dir()?;

    match cli.command {
        Some(Command::Login { server, no_browser }) => login(&store, &server, !no_browser),
        Some(Command::Logout { server }) => logout(&store, server.as_deref()),
        Some(Command::Link {
            server,
            app,
            env,
            sync,
        }) => link(
            &store,
            &dir,
            server.as_deref(),
            app.as_deref(),
            env.as_deref(),
            &sync,
        ),
        Some(Command::Pull { target, sync }) => pull(&store, &dir, &target, &sync),
        Some(Command::Run { target, command }) => run_command(&store, &dir, &target, &command),
        Some(Command::Setup {
            server,
            app,
            token,
            sync,
        }) => setup(&store, &dir, &server, &app, &token, &sync),
        Some(Command::SelfUpdate) => update::self_update().map(|()| ExitCode::SUCCESS),
        None => match cli.legacy.as_slice() {
            [] => pull(&store, &dir, &Target::default(), &cli.sync),
            [server, app, token] => setup(&store, &dir, server, app, token, &cli.sync),
            _ => bail!(
                "expected `envault` on its own to pull, or `envault <server> <app> <token>` to set up"
            ),
        },
    }
}

fn login(store: &Path, server: &str, open_browser: bool) -> Result<ExitCode> {
    auth::login(store, server, open_browser)?;
    let user = api::user(store, server)?;
    println!(
        "Logged in to {} as {} ({}).",
        api::base_url(server),
        user.name,
        user.email
    );
    println!("Run `envault link` in a project to connect it to an app.");
    Ok(ExitCode::SUCCESS)
}

/// The server to use when one wasn't named: your only login.
fn default_server(store: &Path, server: Option<&str>) -> Result<String> {
    if let Some(server) = server {
        return Ok(server.to_string());
    }
    match auth::servers(store)?.as_slice() {
        [] => bail!("you're not logged in. Run `envault login <server>` first."),
        [only] => Ok(only.clone()),
        several => bail!(
            "you're logged in to several servers ({}); choose one with --server.",
            several.join(", ")
        ),
    }
}

fn logout(store: &Path, server: Option<&str>) -> Result<ExitCode> {
    let server = default_server(store, server)?;
    if auth::logout(store, &server)? {
        println!("Logged out of {}.", api::base_url(&server));
        println!(
            "To revoke the login on the server too, remove it under Settings → MCP in Envault."
        );
    } else {
        println!("You weren't logged in to {}.", api::base_url(&server));
    }
    Ok(ExitCode::SUCCESS)
}

fn link(
    store: &Path,
    dir: &Path,
    server: Option<&str>,
    app: Option<&str>,
    env: Option<&str>,
    flags: &SyncFlags,
) -> Result<ExitCode> {
    let server = default_server(store, server)?;
    let apps = api::apps(store, &server)?;
    if apps.is_empty() {
        bail!(
            "your account can't see any apps on {}.",
            api::base_url(&server)
        );
    }

    let chosen = match app {
        Some(wanted) => apps
            .iter()
            .find(|a| {
                a.id.to_string() == wanted
                    || a.slug == wanted
                    || a.name.eq_ignore_ascii_case(wanted)
            })
            .with_context(|| format!("no app you can see matches {wanted:?}"))?,
        None => {
            &apps[choose(
                "Which app?",
                &apps.iter().map(|a| a.name.clone()).collect::<Vec<_>>(),
            )?]
        }
    };

    let environment = match env {
        Some(wanted) => chosen
            .environments
            .iter()
            .find(|e| e.slug == wanted || e.label.eq_ignore_ascii_case(wanted))
            .with_context(|| format!("{} has no environment {wanted:?}", chosen.name))?,
        None if chosen.environments.len() == 1 => &chosen.environments[0],
        None => {
            &chosen.environments[choose(
                "Which environment?",
                &chosen
                    .environments
                    .iter()
                    .map(|e| e.label.clone())
                    .collect::<Vec<_>>(),
            )?]
        }
    };

    let connection = config::Connection {
        server: server.clone(),
        environment: chosen.id.to_string(),
        auth_token: None,
        filename: Some(flags.filename.clone().unwrap_or_else(|| ".env".into())),
        env: Some(environment.slug.clone()),
    };
    config::save(store, dir, &connection)?;
    println!(
        "Linked {} to {} ({}).",
        dir.display(),
        chosen.name,
        environment.label
    );

    let values =
        api::environment_values(store, &server, &connection.environment, &environment.slug)?;
    sync(dir, connection.filename(), &values.values(), flags)?;
    Ok(ExitCode::SUCCESS)
}

/// Asks the person to pick one of `options` and returns its index.
fn choose(question: &str, options: &[String]) -> Result<usize> {
    if !io::stdin().is_terminal() {
        bail!("{question} Pass it with a flag (--app / --env) when not running interactively.");
    }
    println!("{question}");
    for (index, option) in options.iter().enumerate() {
        println!("  {}) {option}", index + 1);
    }
    loop {
        print!("Enter a number [1-{}]: ", options.len());
        io::stdout().flush()?;
        let mut answer = String::new();
        io::stdin().lock().read_line(&mut answer)?;
        if let Ok(n) = answer.trim().parse::<usize>() {
            if (1..=options.len()).contains(&n) {
                return Ok(n - 1);
            }
        }
    }
}

fn setup(
    store: &Path,
    dir: &Path,
    server: &str,
    app: &str,
    token: &str,
    flags: &SyncFlags,
) -> Result<ExitCode> {
    println!("Connecting to {}…", api::base_url(server));
    let setup = api::setup(server, app, token)?;

    let connection = config::Connection {
        server: server.to_string(),
        environment: app.to_string(),
        auth_token: Some(setup.auth_token.clone()),
        filename: Some(flags.filename.clone().unwrap_or_else(|| ".env".into())),
        env: setup.environment.as_ref().map(|e| e.slug.clone()),
    };
    config::save(store, dir, &connection)?;

    let label = setup
        .environment
        .as_ref()
        .map(|e| format!(" ({})", e.label))
        .unwrap_or_default();
    println!("Connected to {}{label}.", setup.app.name);

    sync(dir, connection.filename(), &setup.app.values(), flags)?;
    Ok(ExitCode::SUCCESS)
}

/// The project `dir` belongs to and the connection to use, offering to move
/// a project's old `.envault.json` into the central store.
fn connection(
    store: &Path,
    dir: &Path,
    target: &Target,
    force: bool,
) -> Result<(PathBuf, config::Connection)> {
    let project = config::find_project(store, dir)?
        .context("this folder isn't linked to Envault yet. Run `envault link` (after `envault login <server>`).")?;

    if let config::Source::Legacy(legacy) = &project.source {
        let question = format!(
            "{} holds this project's Envault token. Move it to {} and delete it?",
            config::LEGACY_FILE,
            store.display()
        );
        let move_it = force || (io::stdin().is_terminal() && confirm(&question)?);
        if move_it {
            config::migrate_legacy(store, &project.root, legacy)?;
            println!("Moved {} to {}.", config::LEGACY_FILE, store.display());
        }
    }

    let connection = config::find(
        &project.connections,
        target.server.as_deref(),
        target.app.as_deref(),
    )
    .context("no connection for this project matches that --server/--app")?;

    Ok((project.root, connection))
}

/// An environment's values and what to call it.
struct Fetched {
    app: String,
    environment: String,
    values: Vec<(String, String)>,
}

/// The connection's values: through your `envault login` for linked
/// projects, or with the project's own token for ones set up with a token.
fn fetch(store: &Path, connection: &config::Connection, env: Option<&str>) -> Result<Fetched> {
    match &connection.auth_token {
        Some(token) => {
            let app = api::pull(&connection.server, &connection.environment, token, env)?;
            Ok(Fetched {
                app: app.name.clone(),
                environment: app
                    .environment
                    .as_ref()
                    .map(|e| e.label.clone())
                    .unwrap_or_default(),
                values: app.values(),
            })
        }
        None => {
            let env =
                env.context("this connection has no environment; run `envault link` again")?;
            let found =
                api::environment_values(store, &connection.server, &connection.environment, env)?;
            Ok(Fetched {
                app: found.app.name.clone(),
                environment: found.environment.label.clone(),
                values: found.values(),
            })
        }
    }
}

fn pull(store: &Path, dir: &Path, target: &Target, flags: &SyncFlags) -> Result<ExitCode> {
    let (root, connection) = connection(store, dir, target, flags.force)?;
    let env = target.env.as_deref().or(connection.env.as_deref());
    let fetched = fetch(store, &connection, env)?;

    if fetched.environment.is_empty() {
        println!("Pulling {}.", fetched.app);
    } else {
        println!("Pulling {} ({}).", fetched.app, fetched.environment);
    }

    let filename = flags.filename.as_deref().unwrap_or(connection.filename());
    sync(&root, filename, &fetched.values, flags)?;
    Ok(ExitCode::SUCCESS)
}

/// Writes `values` into the .env file: changed values are replaced in place;
/// keys missing from the file are added only with --constructive.
fn sync(dir: &Path, filename: &str, values: &[(String, String)], flags: &SyncFlags) -> Result<()> {
    let path = dir.join(filename);
    let mut content = match fs::read_to_string(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if !flags.force && !confirm(&format!("{filename} doesn't exist. Create it?"))? {
                bail!("{filename} not found, so nothing was written");
            }
            values.iter().map(|(key, _)| format!("{key}=\n")).collect()
        }
        Err(error) => return Err(error).with_context(|| format!("reading {filename}")),
    };

    let local: HashMap<String, String> = envfile::parse(&content)
        .into_iter()
        .map(|e| (e.key, e.value))
        .collect();
    let mut updated = Vec::new();

    for (key, value) in values {
        match local.get(key) {
            Some(current) if current == value => continue,
            Some(_) => {}
            None => {
                if !flags.constructive
                    || (!flags.force && !confirm(&format!("{key} isn't in {filename}. Add it?"))?)
                {
                    continue;
                }
            }
        }
        content = envfile::set(&content, key, value);
        updated.push(key.as_str());
    }

    if updated.is_empty() {
        println!("{filename} is up to date.");
        return Ok(());
    }

    fs::write(&path, content).with_context(|| format!("writing {filename}"))?;
    println!(
        "Updated {} in {filename}:",
        if updated.len() == 1 {
            "1 variable".into()
        } else {
            format!("{} variables", updated.len())
        }
    );
    for key in updated {
        println!("  {key}");
    }
    Ok(())
}

fn run_command(store: &Path, dir: &Path, target: &Target, command: &[String]) -> Result<ExitCode> {
    let (_, connection) = connection(store, dir, target, false)?;
    let env = target.env.as_deref().or(connection.env.as_deref());
    let values = fetch(store, &connection, env)?.values;

    let (program, args) = command.split_first().context("no command given")?;
    let mut process = Process::new(program);
    process.args(args).envs(values);

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Replace this process so signals and the exit code pass straight through.
        let error = process.exec();
        bail!("couldn't run {program}: {error}");
    }

    #[cfg(not(unix))]
    {
        let status = process
            .status()
            .with_context(|| format!("couldn't run {program}"))?;
        Ok(ExitCode::from(
            status.code().unwrap_or(1).clamp(0, 255) as u8
        ))
    }
}

fn confirm(question: &str) -> Result<bool> {
    if !io::stdin().is_terminal() {
        bail!("{question} (rerun with --force to answer yes without a prompt)");
    }
    print!("{question} [Y/n] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_lowercase().as_str(),
        "" | "y" | "yes"
    ))
}
