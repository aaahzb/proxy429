# Autostart Setup

Proxy429 runs in the **user login session** on Windows and macOS. On Windows it is a tray app with the status light in the system tray. On macOS `Proxy429.app` is a menu-bar app (`LSUIElement` true, no Dock icon) with the status light in the menu bar. Neither shows a terminal window after startup.

For the tray or menu-bar icon to appear, the app must start inside the user login session. On Windows and macOS use **per-user autostart** (Startup folder, `HKCU` Run key, Login Items, or LaunchAgent). Do not install the Windows or macOS GUI app as a system service (Windows Service or launchd daemon): system services run outside the interactive desktop session and the tray icon never appears.

On Linux the release binary runs **headless** with no tray GUI. It serves the web console at `http://127.0.0.1:8080/__logs` and stops on Ctrl+C. Use a per-user systemd service (`systemctl --user`) for autostart on Linux. It starts when you log in and needs no desktop environment. If the proxy should start at boot before you log in, enable lingering for your user. On a headless server a system-level systemd service also works, because there is no tray icon to place.

> Example install paths: Windows `C:\RUN_Utility\Proxy429\proxy429.exe`; macOS `/Applications/Proxy429.app`; Linux `/opt/proxy429/proxy429`. Substitute your actual location for `<install path>` below.

---

## Windows

### Method A: Startup folder (recommended, simplest)

1. Press `Win + R` to open "Run", type `shell:startup` and hit Enter. This opens the current user's Startup folder (`%AppData%\Microsoft\Windows\Start Menu\Programs\Startup`).
2. Find your `proxy429.exe`, **right-drag it into the Startup folder**, release, and choose "Create shortcuts here".
3. Done. The proxy starts automatically at next login, and the status light appears in the tray.

### Method B: Registry (script / command-line friendly)

Write the registry `HKCU\...\Run` as the **current user** (no administrator rights needed). In PowerShell or cmd:

```cmd
reg add "HKCU\Software\Microsoft\Windows\CurrentVersion\Run" /v Proxy429 /t REG_SZ /d "\"C:\RUN_Utility\Proxy429\proxy429.exe\"" /f
```

> Keep the quotes in the path (`\"...\"`) so paths with spaces parse as a whole.

**Disabling autostart**:

```cmd
reg delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Run" /v Proxy429 /f
```

Or just delete the shortcut from the Startup folder.

---

## macOS

### Method A: Login Items (recommended, simplest)

1. Drag `Proxy429.app` to `/Applications/` (the recommended location).
2. Open **System Settings -> General -> Login Items & Extensions** (macOS 13+; older versions: System Preferences -> Users & Groups -> Login Items).
3. Click "+", choose `/Applications/Proxy429.app`, add it.
4. Done. The status light appears in the menu bar automatically at next login.

### Method B: LaunchAgent (command-line / automation friendly)

Create `~/Library/LaunchAgents/com.proxy429.app.plist`:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.proxy429.app</string>
  <key>ProgramArguments</key>
  <array>
    <string>/usr/bin/open</string>
    <string>-a</string>
    <string>/Applications/Proxy429.app</string>
    <string>--args</string>
    <string>-config</string>
    <string>/Users/<your-username>/Library/Application Support/proxy429/config.json</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <false/>
</dict>
</plist>
```

> Launching with `open -a /Applications/Proxy429.app` (as above) enters the menu-bar GUI session properly. Running `Proxy429.app/Contents/MacOS/proxy429` directly also starts the process, but it can miss the GUI login context that `open` sets up.
> The `--args -config ...` lines are optional. Delete them if you don't need to specify a config path.

Load and verify:

```bash
launchctl load ~/Library/LaunchAgents/com.proxy429.app.plist
launchctl list | grep proxy429      # output = loaded
```

**Disabling autostart**:

```bash
launchctl unload ~/Library/LaunchAgents/com.proxy429.app.plist
rm ~/Library/LaunchAgents/com.proxy429.app.plist
```

Or select the app in "Login Items" and click "-" to remove it.

---

## Linux

The Linux release binary is headless, so use a per-user systemd user service. It does not depend on GNOME, KDE, or any other desktop environment.

Create `~/.config/systemd/user/proxy429.service`:

```bash
mkdir -p ~/.config/systemd/user
```

```ini
[Unit]
Description=Proxy429 local LLM proxy

[Service]
ExecStart=/opt/proxy429/proxy429 -no-tray
Restart=on-failure

[Install]
WantedBy=default.target
```

> Change `/opt/proxy429/proxy429` to your actual binary path. `-no-tray` is explicit and also works if you later run a custom tray build. The official Linux binary is already headless with or without it.
> To pin a config file, append `-config /opt/proxy429/config.json` to `ExecStart`. Without `-config`, the proxy looks for `./config.json` in the service working directory (normally your home directory) and otherwise uses `~/.config/proxy429/` (`$XDG_CONFIG_HOME/proxy429/` if set). The web console is then at `http://127.0.0.1:8080/__logs` (or the `listen` port in your config).

Enable and start the service:

```bash
systemctl --user daemon-reload
systemctl --user enable --now proxy429.service
```

Check status and the web console:

```bash
systemctl --user status proxy429.service
curl -fsS http://127.0.0.1:8080/__logs
```

**Disabling and removing autostart**:

```bash
systemctl --user disable --now proxy429.service
rm ~/.config/systemd/user/proxy429.service
systemctl --user daemon-reload
```

**Start before login (optional)**: by default a user service starts when that user logs in and stops when the last session ends. To let `proxy429.service` start at boot and keep running without an interactive login, enable linger:

```bash
sudo loginctl enable-linger "$USER"
```

Disable linger with `sudo loginctl disable-linger "$USER"` when you no longer want it.

**System service on a headless server (optional)**: a system-level unit at `/etc/systemd/system/proxy429.service` managed with `sudo systemctl` is also suitable for servers with no user sessions, because Linux has no tray icon. Use an absolute `-config` path and set `User=` to a dedicated account if you do not want it running as root. Keep `ExecStart=/opt/proxy429/proxy429 -no-tray -config /opt/proxy429/config.json` and set `[Install] WantedBy=multi-user.target` for system units.

---

## Verifying autostart works

After setting up, **reboot the system** (or log out and back in), then check:

- **Windows**: the status-light icon appears in the tray at the bottom-right of the taskbar (grey = idle). Open `http://127.0.0.1:8080/__logs` to confirm.
- **macOS**: the status light appears in the menu bar at the top of the screen. Open `http://127.0.0.1:8080/__logs` to confirm.
- **Linux**: `systemctl --user status proxy429.service` shows `active (running)` and `curl -fsS http://127.0.0.1:8080/__logs` returns the console page. Read recent service output with `journalctl --user -u proxy429.service -n 50`.

If the icon or service does not start, first check that the executable path is right and the config file loads. On Windows and macOS you can temporarily add `"log_file": "proxy.log"` to the config, restart, and read that log file. On Linux use `journalctl --user -u proxy429.service` (or `sudo journalctl -u proxy429.service` for a system unit).

---

## Notes

- Autostart is **per-user** by default: logging in as another user won't start your instance. On Linux with `loginctl enable-linger` enabled, your user service starts at boot even before you log in.
- The proxy's listen port (default `127.0.0.1:8080`) is local-only; autostart doesn't expose the port to the LAN (the forwarding channel is always localhost-only, even if `listen` is mistakenly set to `0.0.0.0`).
- Upgrading: overwrite the executable (Windows `.exe` or macOS `.app`) and the existing autostart entries keep working. On Linux overwrite `proxy429` and restart the service with `systemctl --user restart proxy429.service` (or `sudo systemctl restart proxy429.service` for a system unit).
