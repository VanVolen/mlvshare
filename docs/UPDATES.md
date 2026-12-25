# Updates and releases

## How it works

Every installed MLV Share reads
`https://github.com/VanVolen/mlvshare/releases/latest/download/latest.json`
5 seconds after it starts and then every 6 hours. If that names a newer version,
it offers to install it. Settings are kept: they live in
`%APPDATA%\me.studiomlv.share`, not in the program folder.

Apps download without signing in to GitHub, so the repository (or at least the
one holding the releases) has to be public.

## Publish a version

Commit your changes, then run this with a higher number than the current one:

```powershell
npm run release -- 1.1.0
```

It sets the version everywhere, commits, tags and pushes. GitHub Actions then
tests, builds, signs and publishes. Installed apps offer the update at their
next check.

## The signing key

Apps only install updates signed with the private key that belongs to the public
key in `src-tauri/tauri.conf.json`.

- Private key: `%USERPROFILE%\.tauri\mlv-share.key`, without a password. It is
  not the MLV Mail key.
- GitHub needs its content as the repository secret `TAURI_SIGNING_PRIVATE_KEY`
  (Settings, Secrets and variables, Actions).
- **Back it up.** If it is lost, installed apps accept no more updates and every
  PC needs a manual install.
- Never commit or email it.

To sign a local build (PowerShell):

```powershell
$env:TAURI_SIGNING_PRIVATE_KEY = Get-Content "$env:USERPROFILE\.tauri\mlv-share.key" -Raw
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ""
npm run app:build
```
