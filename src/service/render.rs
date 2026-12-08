//! The text of the service files: a launchd property list and a systemd user unit.

use std::path::Path;

use super::ServiceError;

/// launchd label, also the plist file stem.
pub const LAUNCHD_LABEL: &str = "dev.kanbot.serve";
/// systemd unit name.
pub const SYSTEMD_UNIT: &str = "kanbot.service";

/// Split `KEY=VALUE`; the key must be a valid variable name.
pub fn parse_env(raw: &str) -> Result<(String, String), ServiceError> {
    let bad = || ServiceError::BadEnv(raw.to_string());
    let (key, value) = raw.split_once('=').ok_or_else(bad)?;
    let mut chars = key.chars();
    let first_ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if !first_ok || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(bad());
    }
    Ok((key.to_string(), value.to_string()))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The launchd plist: runs `<exe> serve`, restarts it when it dies, logs to `log`.
pub fn plist(exe: &Path, env: &[(String, String)], log: &Path) -> String {
    let mut vars = String::new();
    for (k, v) in env {
        vars.push_str(&format!(
            "\t\t<key>{}</key>\n\t\t<string>{}</string>\n",
            xml_escape(k),
            xml_escape(v)
        ));
    }
    let log = xml_escape(&log.to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
\t<key>Label</key>\n\
\t<string>{LAUNCHD_LABEL}</string>\n\
\t<key>ProgramArguments</key>\n\
\t<array>\n\
\t\t<string>{exe}</string>\n\
\t\t<string>serve</string>\n\
\t</array>\n\
\t<key>EnvironmentVariables</key>\n\
\t<dict>\n\
{vars}\t</dict>\n\
\t<key>RunAtLoad</key>\n\
\t<true/>\n\
\t<key>KeepAlive</key>\n\
\t<true/>\n\
\t<key>StandardOutPath</key>\n\
\t<string>{log}</string>\n\
\t<key>StandardErrorPath</key>\n\
\t<string>{log}</string>\n\
</dict>\n\
</plist>\n",
        exe = xml_escape(&exe.to_string_lossy()),
    )
}

/// Quote for a systemd `Environment=` or `ExecStart=` word.
fn systemd_quote(s: &str) -> String {
    let escaped = s
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    format!("\"{escaped}\"")
}

/// The systemd user unit: runs `<exe> serve`, restarts it on failure, logs to `log`.
pub fn unit(exe: &Path, env: &[(String, String)], log: &Path) -> String {
    let mut vars = String::new();
    for (k, v) in env {
        vars.push_str(&format!(
            "Environment={}\n",
            systemd_quote(&format!("{k}={v}"))
        ));
    }
    let log = log.to_string_lossy();
    format!(
        "[Unit]\n\
Description=Kanbot kanban board\n\
After=network.target\n\
\n\
[Service]\n\
Type=simple\n\
ExecStart={exe} serve\n\
{vars}Restart=on-failure\n\
RestartSec=3\n\
StandardOutput=append:{log}\n\
StandardError=append:{log}\n\
\n\
[Install]\n\
WantedBy=default.target\n",
        exe = systemd_quote(&exe.to_string_lossy()),
    )
}
