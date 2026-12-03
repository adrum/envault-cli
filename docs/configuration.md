---
title: Configuration
nav_order: 3
---

# Configuration

### .envault.json

Setup writes the connection to `.envault.json` in the project folder:

```json
[{"server":"envault.example.com","environment":"84632","authToken":"…","filename":".env","envaultEnvironment":"production"}]
```

- `environment` is the **app** id (the name predates environments).
- `envaultEnvironment` is the environment pulls use by default.
- The file holds an API token: keep it out of version control. Setup adds it to `.gitignore` for you.

A project can hold connections to several apps or servers; pick one with `--server` and `--app`.

### Environment variables

| Variable | Effect |
|---|---|
| `ENVAULT_ENV` | Default environment for `pull` and `run`, like `--env`. |
| `ENVAULT_NO_UPDATE_CHECK` | Turns off the daily update check. |
| `ENVAULT_INSTALL_DIR` | Where `install.sh` installs the binary (default `~/.local/bin`). |
| `ENVAULT_VERSION` | A release tag for `install.sh` to install, e.g. `v0.1.0`. |

### How values are written

Values are written so Laravel's `.env` parser reads them back unchanged:

- simple values (letters, digits and `_-./:@+,%~^*!?=`) stay unquoted, such as `base64:` keys and URLs;
- other single-line values are single-quoted, which is literal: no `$` expansion, no escapes;
- multi-line values (such as PEM keys) and values containing `'` are double-quoted, with `\`, `"` and `$` escaped.
