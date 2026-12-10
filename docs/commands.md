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

The approval screen asks what the login may change:

- **Read only** (the default): nothing.
- **Propose changes**: the [commands that change things](#managing-environments-and-variables) queue their changes as a proposal, which someone approves on the **Proposals** page in Envault before anything changes. The right choice for AI agents.
- **Make changes directly**: changes apply at once, except in environments whose type needs approval.

To change your mind, run `envault login` again.

`envault login` needs Envault 3.11 or later. With an older server, use [`envault setup`](#setup-tokens) instead.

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

It also works in a folder that isn't linked: pass `--app` and `--env` and it reads that environment with your login, without linking or syncing anything.

```sh
envault run --app billing --env production -- php artisan about
```

## Managing environments and variables

These commands look at and change apps on the server. They're built for scripts and AI agents as much as people:

- **No values are printed.** `vars` lists keys only, `set` reads the value from stdin or a hidden prompt (never from the command line, where it would end up in shell history or an agent's transcript), and `generate` has Envault create values it never sends back.
- **No linked folder needed.** Say what to act on with `--server`, `--app` and `--env`, or `ENVAULT_SERVER`, `ENVAULT_APP` and `ENVAULT_ENV`. In a linked folder they default to its link.
- **`--json`** prints the server's answer for scripts. It never includes values.
- **Permissions apply.** Changes need a login approved to propose or make changes, and you can only change what you could change in the web app.
- **Proposals.** With a login that proposes changes, or in an environment that needs approval, `set`, `generate`, `import` and `push` queue their changes instead of applying them, and print where to review them. See [proposals](#proposals).

### Looking around

```sh
envault apps                                   # apps you can see, with their environments
envault envs --app billing                     # one app's environments and their types
envault envs types                             # types you can create environments with
envault vars --app billing --env staging       # keys, and which are empty, need rotation or can be generated
```

### Setting up a new environment

```sh
envault envs create --app billing --type Staging          # starts empty
envault import .env.example --app billing --env staging --generate
printf '%s' "$STRIPE_KEY" | envault set STRIPE_SECRET --app billing --env staging
```

`import` adds the keys the environment is missing from a template such as `.env.example`, with the template's values. It never changes variables that already exist. With `--generate`, keys Envault knows how to generate (`APP_KEY`, passwords, JWT secrets, key pairs) get fresh values instead of the template's placeholders.

### Set

```sh
envault set STRIPE_SECRET --app billing --env staging            # prompts without echoing
printf '%s' "$VALUE" | envault set STRIPE_SECRET --app billing --env staging
```

Saves one value. The environment must already have the key; add `--create` to add it, and the CLI warns if the new name looks like a typo of an existing key. Saving a value clears the variable's rotation flag.

### Test

```sh
printf '%s' "$EXPECTED" | envault test STRIPE_SECRET --app billing --env production
```

Checks whether a variable holds an expected value without showing it. The expected value is read from stdin or a hidden prompt, like `set`; only its SHA-256 leaves your computer, and the server compares it in constant time. It prints `match`, `no match`, `missing` or `empty` and exits 0, 1, 2 (missing or empty) or 3 (an error), so scripts and agents can confirm a value they set.

Testing needs the same permission as changing the variable. Each key can be tested 5 times a minute and 100 times a day, and every test appears in the app's activity log (without the value).

### Generate

```sh
envault generate APP_KEY JWT_SECRET --app billing --env staging
```

Envault generates and saves new values on the server. The CLI never sees them; run `envault pull` where you need them. This is how an agent can rotate a flagged secret without reading it. Key pairs, such as Passport's, are saved together. Add `--create` for keys the environment doesn't have yet.

### Push

```sh
envault push --app billing --env local
```

Sends changed and new keys from your `.env` (or `--file`) to Envault, after listing which keys will change; `--force` skips the question. It only works for environments whose type an admin marked **Local development**, so a laptop's `.env` can never overwrite staging or production.

### Proposals

```sh
envault proposals --pending                 # proposals waiting for review
envault proposals --app billing --env production
envault proposals --wait 12                 # wait until #12 is reviewed
```

Changes queued for approval collect in one proposal per person, app and environment until someone reviews it on the **Proposals** page in Envault. There they see a diff (values stay hidden until they choose to show them) and approve all of it, some of it, or reject it. Generated values are only created when the proposal is approved. A change to a variable that someone edited after it was proposed is skipped rather than overwriting the newer value. Proposals expire after 7 days.

`--wait` checks every few seconds until the proposal is reviewed, prints what happened to each change, and exits 0 if anything was approved or 1 if not, so an agent can wait for the person before carrying on.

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
