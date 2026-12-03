//! Envault CLI: sync a project's `.env` with Envault, or run a command with
//! the variables injected so they never touch disk.

mod api;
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

    /// Set up with the command copied from an app's page: `envault <server> <app> <token>`.
    #[arg(hide = true, num_args = 0..=3)]
    legacy: Vec<String>,

    #[command(flatten)]
    sync: SyncFlags,
}

#[derive(Subcommand)]
enum Command {
    /// Connect this project to an app with a setup token from its page in Envault, then sync.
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
    /// Environment to use (slug or id) instead of the one chosen at setup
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

    match cli.command {
        Some(Command::Setup {
            server,
            app,
            token,
            sync,
        }) => setup(&dir, &server, &app, &token, &sync),
        Some(Command::Pull { target, sync }) => pull(&dir, &target, &sync),
        Some(Command::Run { target, command }) => run_command(&dir, &target, &command),
        Some(Command::SelfUpdate) => update::self_update().map(|()| ExitCode::SUCCESS),
        None => match cli.legacy.as_slice() {
            [] => pull(&dir, &Target::default(), &cli.sync),
            [server, app, token] => setup(&dir, server, app, token, &cli.sync),
            _ => bail!(
                "expected `envault <server> <app> <token>` to set up, or `envault` on its own to pull"
            ),
        },
    }
}

fn setup(dir: &Path, server: &str, app: &str, token: &str, flags: &SyncFlags) -> Result<ExitCode> {
    println!("Connecting to {}…", api::base_url(server));
    let setup = api::setup(server, app, token)?;

    let connection = config::Connection {
        server: server.to_string(),
        environment: app.to_string(),
        auth_token: setup.auth_token.clone(),
        filename: Some(flags.filename.clone().unwrap_or_else(|| ".env".into())),
        env: setup.environment.as_ref().map(|e| e.slug.clone()),
    };
    let store = config::store_dir()?;
    config::save(&store, dir, &connection)?;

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
fn connection(dir: &Path, target: &Target, force: bool) -> Result<(PathBuf, config::Connection)> {
    let store = config::store_dir()?;
    let project = config::find_project(&store, dir)?.context(
        "this folder isn't connected to Envault yet. Run the setup command from the app's page in Envault.",
    )?;

    if let config::Source::Legacy(legacy) = &project.source {
        let question = format!(
            "{} holds this project's Envault token. Move it to {} and delete it?",
            config::LEGACY_FILE,
            store.display()
        );
        let move_it = force || (io::stdin().is_terminal() && confirm(&question)?);
        if move_it {
            config::migrate_legacy(&store, &project.root, legacy)?;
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

fn pull(dir: &Path, target: &Target, flags: &SyncFlags) -> Result<ExitCode> {
    let (root, connection) = connection(dir, target, flags.force)?;
    let environment = target.env.as_deref().or(connection.env.as_deref());
    let app = api::pull(
        &connection.server,
        &connection.environment,
        &connection.auth_token,
        environment,
    )?;

    if let Some(environment) = &app.environment {
        println!("Pulling {} ({}).", app.name, environment.label);
    }

    let filename = flags.filename.as_deref().unwrap_or(connection.filename());
    sync(&root, filename, &app.values(), flags)?;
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

fn run_command(dir: &Path, target: &Target, command: &[String]) -> Result<ExitCode> {
    let (_, connection) = connection(dir, target, false)?;
    let environment = target.env.as_deref().or(connection.env.as_deref());
    let app = api::pull(
        &connection.server,
        &connection.environment,
        &connection.auth_token,
        environment,
    )?;

    let (program, args) = command.split_first().context("no command given")?;
    let mut process = Process::new(program);
    process.args(args).envs(app.values());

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
