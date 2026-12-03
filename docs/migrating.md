---
title: Migrating from npx envault
nav_order: 5
---

# Migrating from `npx envault`

The CLI reads and writes the same `.envault.json` as the Node.js CLI, so an existing project needs no setup:

1. [Install the CLI](index.md#install).
2. Run `envault` instead of `npx envault`.

The setup command shown on an app's page works with both: replace `npx envault` with `envault`.

What's different:

- **No Node.js needed**: it's a single binary.
- **Pulls stay on one environment.** The environment chosen at setup is remembered, and `--env` picks another for one run.
- **`envault run`** injects variables into a command without writing a `.env` file.
- **Values are quoted so Laravel can read them**, including values with spaces, `$` or quotes, which the Node.js CLI could write in a form Laravel rejects.
- **Self-updates** from GitHub Releases.

The flags `--constructive`, `--force` and `--filename` work as before.
