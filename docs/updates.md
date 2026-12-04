---
title: Updates
nav_order: 4
---

# Updates

### Automatic update notices

At most once a day, the CLI checks GitHub Releases in the background while a command runs. When a newer version exists, it says so at the end of the command's output (even after an error), along with how to update. The check never makes a command fail, and only waits briefly the very first time, when there's no earlier result. It's off in CI (when `CI` is set), when output isn't a terminal, and when `ENVAULT_NO_UPDATE_CHECK` is set.

### Updating

```sh
envault self-update
```

The CLI downloads the build for your platform from the latest release, checks it against the release's published SHA-256, and replaces itself. Nothing changes if the checksum doesn't match. It needs write access to the folder the binary is installed in.

### Verifying a download

Every release asset has a `.sha256` file beside it, and a build provenance attestation recording the workflow and commit that built it. With the GitHub CLI:

```sh
gh attestation verify envault-aarch64-apple-darwin --repo adrum/envault-cli
```

### Platforms

| Platform | Release asset |
|---|---|
| macOS, Apple silicon | `envault-aarch64-apple-darwin` |
| macOS, Intel | `envault-x86_64-apple-darwin` |
| Linux, x86_64 | `envault-x86_64-unknown-linux-musl` |
| Linux, ARM64 | `envault-aarch64-unknown-linux-musl` |
| Windows, x86_64 | `envault-x86_64-pc-windows-msvc.exe` |

The Linux builds are static, so they run on any distribution.
