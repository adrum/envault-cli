---
title: Configuration
nav_order: 3
---

# Configuration

### Where logins and connections are stored

The CLI keeps its files in one folder outside your projects:

- `credentials.json`: your `envault login` for each server;
- `projects.json`: which app and environment each project folder is linked to;
- `settings.json`: your current server.

| System | Folder |
|---|---|
| macOS and Linux | `$XDG_CONFIG_HOME/envault/`, or `~/.config/envault/` |
| Windows | `%APPDATA%\envault\` |

Both files are readable only by you.

Projects are keyed by folder, so nothing is written into the project. Set `ENVAULT_CONFIG_DIR` to use another folder.

If you move or rename a project folder, run `envault link` in it again.

### Projects set up with the Node.js CLI

Older projects keep their connection in a `.envault.json` file in the project folder. The CLI still reads it, and offers to move it into the central file and delete it (`--force` moves it without asking).

### Environment variables

| Variable | Effect |
|---|---|
| `ENVAULT_ENV` | Default environment, like `--env`. |
| `ENVAULT_APP` | Default app for `envs`, `vars`, `set`, `generate`, `import` and `push`, like `--app`. |
| `ENVAULT_SERVER` | Server to use instead of the current one, like `--server`. |
| `ENVAULT_CONFIG_DIR` | Where connections are stored, instead of the default above. |
| `ENVAULT_NO_UPDATE_CHECK` | Turns off the daily update check. |
| `ENVAULT_INSTALL_DIR` | Where `install.sh` installs the binary (default `~/.local/bin`). |
| `ENVAULT_VERSION` | A release tag for `install.sh` to install, e.g. `v0.2.0`. |

### How values are written

Values are written so Laravel's `.env` parser reads them back unchanged:

- simple values (letters, digits and `_-./:@+,%~^*!?=`) stay unquoted, such as `base64:` keys and URLs;
- other single-line values are single-quoted, which is literal: no `$` expansion, no escapes;
- multi-line values (such as PEM keys) and values containing `'` are double-quoted, with `\`, `"` and `$` escaped.
