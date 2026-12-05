---
title: Commands
nav_order: 2
---

# Commands

### Login

```sh
envault login envault.example.com
```

Signs you in to a server (OAuth device flow). Without a server, it signs in to your current server again. The CLI shows a short code and opens your browser; check the code matches, approve it, and the CLI is signed in. SSO and passkeys work as they do on the website. One login covers every project on the computer. Logins refresh themselves and are stored in your [config folder](configuration.md).

```
To sign in, open https://envault.example.com/oauth/device
and enter this code:

    WDJB-MJHT
```

Signing in over SSH or on a machine without a browser? Use `--no-browser`, then open the link on any device, such as your phone, and enter the code.

Servers older than Envault 3.11 don't offer the device flow. With those, the CLI signs in through a browser on the same computer instead, which needs `http://127.0.0.1` in the server's `MCP_REDIRECT_DOMAINS`.

### Link

```sh
envault link
envault link --app acme-storefront --env production
```

Connects the current folder to an app and environment, then syncs the `.env` file. Without flags it lists the apps and environments you can see and asks; `--app` takes an id, slug or name and `--env` a slug or name. If you're signed in to more than one server, add `--server`. Commands find the project from any subfolder.

### Several servers

You can be logged in to several Envault servers at once, like kubectl contexts. Each project remembers the server it's linked to, so `pull` and `run` always use the right one. The **current server** is the default for `login`, `link` and `logout` when you don't pass `--server`:

```sh
envault servers                  # list your logins; * marks the current one
envault use envault.example.com  # make it the current server
```

Logging in to a server makes it current. `ENVAULT_SERVER` overrides the current server for one command or script.

### Logout

```sh
envault logout
```

Forgets your login to a server. To revoke it on the server as well, remove it under **Settings → MCP** in Envault.

### Pull

```sh
envault
envault pull
```

Updates the `.env` file with the latest values from the linked environment.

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

### Setup tokens

```sh
envault <server> <app> <token>
envault setup <server> <app> <token>
```

The older way to connect a project, with the one-time setup command from an app's page. It stores an API token for the project instead of using your login. It keeps working, but `envault login` and `envault link` are simpler and keep tokens off the command line.
