---
title: Home
nav_order: 1
permalink: /
---

# Envault CLI

A single binary that keeps a project's `.env` file in step with [Envault](https://adrum.github.io/envault/), or runs a command with your variables without writing them to disk. It can also set up environments and variables without ever printing a value, so scripts and AI agents can use it safely (see [managing environments and variables](commands.md#managing-environments-and-variables)). It updates itself from GitHub Releases.

### Install

macOS and Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/adrum/envault-cli/main/install.sh | sh
```

The script picks the build for your machine, checks its SHA-256 and installs it to `~/.local/bin`. Windows builds are attached to each [release](https://github.com/adrum/envault-cli/releases).

### Quick start

1. Sign in once on this computer. It shows a code; approve it in the browser that opens:

   ```sh
   envault login envault.example.com
   ```

2. In a project folder, pick the app and environment it uses:

   ```sh
   envault link
   ```

3. Pull the latest values whenever you need them:

   ```sh
   envault
   ```

No tokens to copy, and nothing is written into your project except `.env`.

Or skip the file entirely and run your app with the variables set:

```sh
envault run -- php artisan serve
```

See [commands](commands.md) for everything the CLI can do.
