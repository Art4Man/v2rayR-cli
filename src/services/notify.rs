use crate::services::app_logger;
use crate::utils::process::run;
use std::process::Command;

/// Shows a desktop notification. Without a desktop it only reaches the app log.
/// The texts are passed as data, because server names come from subscriptions.
pub fn send(title: &str, body: &str) {
    app_logger::info("notification", &format!("{}: {}", title, body));
    if let Err(e) = run(&mut command(title, body)) {
        app_logger::warn("notification", &format!("{:#}", e));
    }
}

#[cfg(target_os = "macos")]
fn command(title: &str, body: &str) -> Command {
    let mut command = Command::new("osascript");
    command
        .args(["-e", "on run argv"])
        .args([
            "-e",
            "display notification (item 2 of argv) with title (item 1 of argv)",
        ])
        .args(["-e", "end run", "--", title, body]);
    command
}

#[cfg(all(unix, not(target_os = "macos")))]
fn command(title: &str, body: &str) -> Command {
    let mut command = Command::new("notify-send");
    command.args(["--app-name=v2rayR", "--", title, body]);
    command
}

#[cfg(windows)]
fn command(title: &str, body: &str) -> Command {
    // Toasts need the ID of an installed app; PowerShell's own always exists
    const SCRIPT: &str = r"
$ErrorActionPreference = 'Stop'
$manager = [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]
$xml = $manager::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02)
$text = $xml.GetElementsByTagName('text')
$text.Item(0).AppendChild($xml.CreateTextNode($env:V2RAYR_TITLE)) | Out-Null
$text.Item(1).AppendChild($xml.CreateTextNode($env:V2RAYR_BODY)) | Out-Null
$toast = [Windows.UI.Notifications.ToastNotification, Windows.UI.Notifications, ContentType = WindowsRuntime]::new($xml)
$app = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe'
$manager::CreateToastNotifier($app).Show($toast)";
    let mut command = Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("V2RAYR_TITLE", title)
        .env("V2RAYR_BODY", body);
    command
}
