# Start with the computer

These are examples. The bot never installs them. Try `sf-bot daemon` by hand first and watch the log.
The daemon needs `dry_run = false`, otherwise it only waits. It has no action or time limit.

All examples run as your own user after you log in, because the password is in your keyring.
To stop the bot, use **Stop** in the GUI. It starts again the next time you log in.

## macOS

Put the program in `/usr/local/bin` or change the path in `sf-bot.plist`.

```sh
cp autostart/sf-bot.plist ~/Library/LaunchAgents/
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/sf-bot.plist
```

Remove it:

```sh
launchctl bootout gui/$(id -u)/sf-bot
rm ~/Library/LaunchAgents/sf-bot.plist
```

After an update of the program macOS may ask again whether it may read the password.

## Windows

In PowerShell, with the real path of the program. The time limit of 0 means none:

```powershell
$action = New-ScheduledTaskAction -Execute "C:\Tools\sf-bot.exe" -Argument "daemon"
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
$settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit 0 -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
Register-ScheduledTask -TaskName "sf-bot" -Action $action -Trigger $trigger -Settings $settings
```

A console window stays open while the bot plays. Remove it with `Unregister-ScheduledTask -TaskName "sf-bot"`.

## Linux

Put the program in `~/.local/bin`. The keyring must be unlocked, which most desktops do at login.

```sh
mkdir -p ~/.config/systemd/user
cp autostart/sf-bot.service ~/.config/systemd/user/
systemctl --user enable --now sf-bot
```

Remove it with `systemctl --user disable --now sf-bot`.

## Tested?

The macOS file was only checked for valid syntax. The Windows and Linux examples have not been run.
