---
title: Configuration
nav_order: 3
---

# Configuration

### Where connections are stored

Setup saves each project's connection in one file outside your projects:

| System | Location |
|---|---|
| macOS and Linux | `$XDG_CONFIG_HOME/envault/projects.json`, or `~/.config/envault/projects.json` |
| Windows | `%APPDATA%\envault\projects.json` |

Connections are keyed by the project's folder, so nothing is written into the project and no token ends up in a working tree. The file holds API tokens, so it's readable only by you. Set `ENVAULT_CONFIG_DIR` to use another folder.

If you move or rename a project folder, run its setup command again.

### Projects set up with the Node.js CLI

Older projects keep their connection in a `.envault.json` file in the project folder. The CLI still reads it, and offers to move it into the central file and delete it (`--force` moves it without asking).

### Environment variables

| Variable | Effect |
|---|---|
| `ENVAULT_ENV` | Default environment for `pull` and `run`, like `--env`. |
| `ENVAULT_CONFIG_DIR` | Where connections are stored, instead of the default above. |
| `ENVAULT_NO_UPDATE_CHECK` | Turns off the daily update check. |
| `ENVAULT_INSTALL_DIR` | Where `install.sh` installs the binary (default `~/.local/bin`). |
| `ENVAULT_VERSION` | A release tag for `install.sh` to install, e.g. `v0.2.0`. |

### How values are written

Values are written so Laravel's `.env` parser reads them back unchanged:

- simple values (letters, digits and `_-./:@+,%~^*!?=`) stay unquoted, such as `base64:` keys and URLs;
- other single-line values are single-quoted, which is literal: no `$` expansion, no escapes;
- multi-line values (such as PEM keys) and values containing `'` are double-quoted, with `\`, `"` and `$` escaped.
