---
title: Migrating from npx envault
nav_order: 5
---

# Migrating from `npx envault`

The CLI reads the Node.js CLI's `.envault.json`, so an existing project needs no setup:

1. [Install the CLI](index.md#install).
2. Run `envault` instead of `npx envault`. It offers to move the project's `.envault.json` into your [config folder](configuration.md), so the token no longer sits in the project.

If teammates still use `npx envault` in the same project, keep the file: they need it.

The setup command shown on an app's page works with both: replace `npx envault` with `envault`.

What's different:

- **No Node.js needed**: it's a single binary.
- **Sign in instead of copying tokens.** `envault login` once, then `envault link` in each project.
- **No files in your project.** Logins and links live in your config folder, and `.gitignore` is left alone.
- **Pulls stay on one environment.** The environment chosen at setup is remembered, and `--env` picks another for one run.
- **`envault run`** injects variables into a command without writing a `.env` file.
- **Values are quoted so Laravel can read them**, including values with spaces, `$` or quotes, which the Node.js CLI could write in a form Laravel rejects.
- **Self-updates** from GitHub Releases.

The flags `--constructive`, `--force` and `--filename` work as before.
