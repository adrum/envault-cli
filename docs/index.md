---
title: Home
nav_order: 1
permalink: /
---

# Envault CLI

A single binary that keeps a project's `.env` file in step with [Envault](https://adrum.github.io/envault/), or runs a command with your variables without writing them to disk. It updates itself from GitHub Releases.

### Install

macOS and Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/adrum/envault-cli/main/install.sh | sh
```

The script picks the build for your machine, checks its SHA-256 and installs it to `~/.local/bin`. Windows builds are attached to each [release](https://github.com/adrum/envault-cli/releases).

### Quick start

1. On an app's page in Envault, pick an environment and copy its setup command.
2. Run it in your project folder:

   ```sh
   envault envault.example.com 84632 iCNaGGLou6v0mRas
   ```

3. Later, pull the latest values with:

   ```sh
   envault
   ```

Or skip the file entirely and run your app with the variables set:

```sh
envault run -- php artisan serve
```

See [commands](commands.md) for everything the CLI can do.
