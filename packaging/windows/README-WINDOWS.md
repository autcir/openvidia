# OpenVidia on Windows

OpenVidia gives your machine an OpenAI-compatible endpoint on `http://127.0.0.1:1919`
that talks to models hosted by NVIDIA, with several keys rotating in the background.
It works the same on Windows as on Linux: this folder is the Windows build.

There is no service manager here, so the proxy runs in a terminal window, or you
can let it start with your session (see step 4).

## 1. You need

- Windows 10 or 11, 64 bit.
- One or more API keys from [build.nvidia.com](https://build.nvidia.com). They are
  free to create, and the proxy rotates them for you.
- Nothing else: no Python, no Docker, no database.

## 2. Install

Open PowerShell in this folder and run:

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

The script copies `openvidia-rs.exe` to
`%LOCALAPPDATA%\openvidia\bin\openvidia-rs.exe`, adds that folder to your user
PATH and tells you the command to use in a new terminal.

To remove it later, run `install.ps1 -Uninstall`.

## 3. First run

In a new PowerShell window:

```powershell
openvidia-rs setup
```

It asks for the NVIDIA keys one by one (they are stored in
`%APPDATA%\openvidia\keys.json`, never printed) and writes the OpenCode and Jcode
configuration for your user. Then:

```powershell
openvidia-rs
```

opens the dashboard in your browser and starts the proxy. The dashboard address
carries a control token as a URL parameter, exactly like Jupyter; the page moves
the token into sessionStorage so it stays out of the history and the address bar.
Never paste a dashboard URL that contains `?token=` into a chat, an issue or a
screenshot.

To keep the proxy in the foreground, or inside a service you control yourself:

```powershell
openvidia-rs foreground
```

## 4. Start with your session (optional)

```powershell
schtasks /Create /TN "OpenVidia" /TR "'%LOCALAPPDATA%\openvidia\bin\openvidia-rs.exe' foreground" /SC ONLOGON /RL LIMITED
```

Remove it with `schtasks /Delete /TN "OpenVidia" /F`.

## 5. Tell your clients

Any OpenAI-compatible client points at the local endpoint instead of the NVIDIA
one. With OpenCode, after `openvidia-rs setup`:

- `OPENAI_BASE_URL=http://127.0.0.1:1919/v1` and `OPENAI_API_KEY=openvidia`
- model names arrive as they are: `nvidia/nemotron-3-ultra-550b-a55b` and friends.

## Troubleshooting

- `.\openvidia-rs.exe : running scripts is disabled on this system`: that is the
  PowerShell execution policy, not the program. Use the `-ExecutionPolicy Bypass`
  line above.
- The dashboard answers on loopback only. `0.0.0.0` means "all my interfaces",
  not "published".
- Everything the program writes lives in two folders, both under your user
  profile: `%APPDATA%\openvidia` (keys, token, configuration) and
  `%LOCALAPPDATA%\openvidia` (the installed binary). Delete both to start clean.
- `openvidia-rs doctor` prints where it reads and writes, and checks the keys
  without revealing them.

## How this package is produced

CI builds this zip on the persistent self-hosted runner with
`mingw-w64-gcc` installed, so no GitHub-hosted runner and no manual build are
involved:

```bash
rustup target add x86_64-pc-windows-gnu
cargo build --release --manifest-path rust/Cargo.toml --locked -p ov-app --target x86_64-pc-windows-gnu
packaging/windows/package.sh
```

Before that job existed, the binary was checked under Wine on Linux: the same
request answered by the Linux build and the Windows build matched on version,
listen port, key count, catalog, logo endpoint and a real chat completion.
WebView2 does not run under Wine, so the dashboard window itself still needs a
real Windows machine.