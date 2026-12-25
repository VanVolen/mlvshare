# MLV Share

Remote desktop for Studio MLV: see and control another Windows PC, built for the office network and usable from outside.

## Install

Run the newest `MLV Share` installer on **both** PCs. It asks for administrator rights once, to install the app and to let it through Windows Firewall. The installer is not code-signed, so Windows SmartScreen may show "Windows protected your PC": choose *More info*, then *Run anyway*.

## Updates

MLV Share looks for a new version on GitHub at every start and every 6 hours. When there is one it shows a notice with **Install and restart**; if only the tray icon is running, the notice is a small window at the bottom right. You can also check under *Settings*, *Updates*. Installing needs administrator rights on that PC, and the Windows prompt for them cannot be answered from a remote session. Version 1.0.0 has no update check, so it has to be replaced by hand once.

How to publish a version: [docs/UPDATES.md](docs/UPDATES.md).

## Use it in the office

1. On the PC you want to reach, open MLV Share. **This PC** shows its address and one-time password.
2. On your PC, open **Connect**. PCs on the same network are listed; click one, or type an address, IP or PC name.
3. Enter the password, or choose **Ask for approval** and have someone there click Accept.

To reach a PC with nobody at it: set a **permanent password** under This PC, turn on **Start with Windows** in Settings, and turn off sleep in Windows on that PC.

In a session, while its window is in front, every key goes to the other PC, including Win+D, Alt+Tab and Ctrl+Esc. Two stay out: Ctrl+Alt+Del always belongs to your own PC, and Win+L is not passed on, because the lock screen cannot be shared. To get back to your own PC, click outside the session window or use its buttons. Drop files on the window to send them (they land in Downloads\MLV Share), text copied on one side can be pasted on the other, and the toolbar has display, quality, view only and full screen. In full screen, move the pointer to the top edge to get the toolbar back.

## Use it from anywhere

The 9-digit address works from other networks when both PCs can reach a **relay server**. The relay introduces the two PCs. After that they talk directly if their routers allow it, otherwise the relay passes the encrypted data on. By default these are the free public servers of n0, the makers of iroh. They have speed limits and no uptime guarantee.

The dot at the top of the app says which case you are in:

| It says | Meaning |
| --- | --- |
| Reachable from anywhere | The address works from any network. |
| Reachable on this network only | No relay can be reached, so only the local network works. |

If it says *this network only*, use one of these:

1. **Unblock the relays.** Ask whoever runs the network, or the internet provider, to allow `*.relay.n0.iroh.link` (HTTPS, and UDP port 7842). Some security filters block it.
2. **VPN.** Put both PCs in the same VPN, such as Tailscale or the company VPN, and connect to the PC's VPN IP.
3. **Router.** Forward UDP ports 47777 and 47778 to the PC and connect to the office's public IP. *Open a port in the router* in Settings tries to do this for you and makes the 9-digit address work, if the router supports UPnP and has a public IP.
4. **Own relay.** Run [iroh-relay](https://github.com/n0-computer/iroh) on a server with a domain name and enter its address in Settings on every PC.

## Security

- Every connection is encrypted end to end (QUIC with TLS 1.3). A relay cannot read or change it.
- Nobody gets in without a password or a click on Accept. The password check (SPAKE2) reveals nothing to an eavesdropper and also proves the *host* is genuine. Five wrong passwords lock further attempts for 30 seconds, doubling each time.
- The one-time password changes after every visit. The permanent password is stored only as an Argon2id hash. Passwords you choose to remember go to Windows Credential Manager.
- While someone is connected, a small bar on the controlled PC shows who, with a Disconnect button.
- What is public: anyone who knows a 9-digit address can look up that PC's public key and relay server. If you turn on *Open a port in the router*, its public IP as well. The PC's name is shown only on the local network.
- Settings and this PC's private key are in `%APPDATA%\me.studiomlv.share\config.json`. Do not copy that file to another PC.

## Limits

- Windows 10 and 11 only.
- Works while someone is signed in. The lock screen, the sign-in screen and administrator prompts (UAC) are not shown remotely. Programs running as administrator can be controlled after *Restart as administrator* under This PC.
- No sound, and Ctrl+Alt+Del cannot be sent. Folders have to be zipped before sending.
- If several people watch one PC, they share the chosen display and quality.

## How it works

| Part | Where |
| --- | --- |
| Screen capture on the graphics card (DXGI Desktop Duplication) | `crates/core/src/capture.rs` |
| H.264 on the graphics card's encoder, with a software fallback | `crates/core/src/encoder.rs` |
| Delay and bitrate control | `crates/core/src/stream.rs` |
| Login | `crates/core/src/auth.rs` |
| Addresses, relays, direct paths | `crates/core/src/net.rs`, `discovery.rs` |
| Windows, tray, commands | `src-tauri/src` |
| Interface | `src` |
| Decoding and drawing in the session window | `src/decoder.worker.ts` |

## Build and test

Needs Node.js, Rust and the Visual Studio C++ build tools.

```powershell
npm install
npm run app:build
```

The installer lands in `target\release\bundle\nsis`. The build also signs the update, which needs the key described in [docs/UPDATES.md](docs/UPDATES.md); without it the last step fails, after the installer is made.

```powershell
cargo test -p mlvshare-core
```

```powershell
cargo run -p mlvshare-core --example probe -- ip
```

```powershell
node scripts/e2e.mjs
```

`probe` streams this PC to itself (`ip`, `ask`, `number` or `relay`). `e2e.mjs` does the same with two copies of the finished app, uses a small test window with mouse and keyboard, and saves screenshots to `e2e-out`. `e2e.mjs keys` tests the system shortcuts. Leave mouse and keyboard alone while they run.
