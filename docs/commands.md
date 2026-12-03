---
title: Commands
nav_order: 2
---

# Commands

### Setup

```sh
envault <server> <app> <token>
envault setup <server> <app> <token>
```

Connects the project to the environment the token was issued for, using the setup command from an app's page. The token is single-use and expires after 10 minutes. Setup:

- saves the connection, including its API token, in your [config folder](configuration.md), not in the project;
- updates your `.env` (see the sync options below).

Commands find the project from any subfolder.

`<server>` may be a host name (HTTPS is assumed) or a full URL such as `http://localhost:8000`.

### Pull

```sh
envault
envault pull
```

Updates the `.env` file with the latest values from the environment chosen at setup.

| Option | What it does |
|---|---|
| `--env <slug or id>`, `-e` | Use another environment of the same app for this run. Also `ENVAULT_ENV`. |
| `--constructive`, `-c` | Also add variables that aren't in the file yet (asks first). |
| `--force` | Answer yes to every prompt, for scripts. |
| `--filename <name>` | Use a different file than `.env`. |
| `--server`, `--app` | Choose a connection when the project has several. |

Changed values are replaced in place, so the file's order and comments stay put. By default only keys already in the file are updated; if the file doesn't exist, it's created with every key.

### Run

```sh
envault run -- <command> [args...]
```

Fetches the variables and starts the command with them set. Nothing is written to disk. Accepts `--env`, `--server` and `--app`. The command replaces the CLI's process, so signals and the exit code pass straight through.

```sh
envault run -- php artisan migrate
envault run --env staging -- npm run build
```

### Self-update

```sh
envault self-update
```

Installs the latest release for your platform after checking it against the release's SHA-256. See [updates](updates.md).
