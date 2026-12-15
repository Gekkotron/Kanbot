//! The Gemini CLI quota source (docs/BEHAVIOR.md, A.1.6): Gemini CLI's own login token from
//! `~/.gemini/oauth_creds.json` is sent to the Code Assist quota endpoint with `curl`. Kanbot
//! never refreshes the token, and the token never reaches an argv (the headers go through a
//! 0600 file that is deleted afterwards; the JSON request bodies hold no secret), an error
//! text or a log line.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::cmd::Cmd;
use super::usage::{UsageSource, curl_with_headers, read_small};
use crate::domain::usage::Reading;
use crate::domain::usage_parse::parse_gemini_quota;

/// The Code Assist API; each call is `<base>:<method>`.
pub const GEMINI_BASE: &str = "https://cloudcode-pa.googleapis.com/v1internal";

/// The real source: Gemini CLI's login token plus `curl`.
pub struct GeminiUsage {
    pub cmd: Arc<dyn Cmd>,
    /// `~/.gemini/oauth_creds.json`.
    pub creds_file: Option<PathBuf>,
    /// `~/.gemini/settings.json`, which says how Gemini logs in.
    pub settings_file: Option<PathBuf>,
    /// Directory for the short-lived header file.
    pub scratch: PathBuf,
    /// The worker model whose bucket is read.
    pub model: Mutex<Option<String>>,
    /// Environment lookup (`GOOGLE_CLOUD_PROJECT`, `GOOGLE_CLOUD_PROJECT_ID`).
    pub env: fn(&str) -> Option<String>,
    /// The clock, in milliseconds since the epoch.
    pub now_ms: fn() -> i64,
    /// The Code Assist project, kept after the first good answer.
    pub project: Mutex<Option<String>>,
}

fn system_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl GeminiUsage {
    /// Settings read from this process: the files under `~/.gemini` and the environment.
    pub fn from_process(cmd: Arc<dyn Cmd>, scratch: PathBuf, model: Option<String>) -> Self {
        let dir = directories::BaseDirs::new().map(|b| b.home_dir().join(".gemini"));
        GeminiUsage {
            cmd,
            creds_file: dir.as_ref().map(|d| d.join("oauth_creds.json")),
            settings_file: dir.map(|d| d.join("settings.json")),
            scratch,
            model: Mutex::new(model),
            env: crate::config::env_var,
            now_ms: system_now_ms,
            project: Mutex::new(None),
        }
    }

    /// `Err` when Gemini does not log in with a Google account.
    fn check_auth_type(&self) -> Result<(), String> {
        let kind = self
            .settings_file
            .as_ref()
            .and_then(|f| read_small(f))
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| {
                v.pointer("/security/auth/selectedType")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
        match kind.as_deref() {
            None | Some("oauth-personal") => Ok(()),
            Some(_) => Err("Gemini uses an API key: no quota to read".into()),
        }
    }

    /// The access token, or why there is none.
    fn token(&self) -> Result<String, String> {
        let v: Value = self
            .creds_file
            .as_ref()
            .and_then(|f| read_small(f))
            .and_then(|t| serde_json::from_str(t.trim()).ok())
            .unwrap_or(Value::Null);
        let token = v
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .ok_or("no Gemini login found: log in with gemini")?;
        if v.get("expiry_date")
            .and_then(Value::as_i64)
            .is_some_and(|e| e <= (self.now_ms)())
        {
            return Err("the Gemini login has expired; it renews the next time gemini runs".into());
        }
        Ok(token.to_string())
    }

    fn post(&self, token: &str, method: &str, body: &Value) -> Result<String, String> {
        curl_with_headers(
            &*self.cmd,
            &self.scratch,
            &format!("{GEMINI_BASE}:{method}"),
            "POST",
            &[
                ("Authorization", &format!("Bearer {token}")),
                ("Content-Type", "application/json"),
                ("User-Agent", "GeminiCLI"),
            ],
            Some(&body.to_string()),
        )
    }

    /// The project id: the environment's, the kept one, else asked of `loadCodeAssist`.
    fn project(&self, token: &str) -> Result<(String, bool), String> {
        let from_env = ["GOOGLE_CLOUD_PROJECT", "GOOGLE_CLOUD_PROJECT_ID"]
            .iter()
            .filter_map(|k| (self.env)(k))
            .map(|v| v.trim().to_string())
            .find(|v| !v.is_empty() && !v.chars().all(|c| c.is_ascii_digit()));
        if let Some(p) = from_env {
            return Ok((p, false));
        }
        if let Some(p) = self
            .project
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return Ok((p, false));
        }
        let body = json!({"metadata": {
            "ideType": "IDE_UNSPECIFIED",
            "platform": "PLATFORM_UNSPECIFIED",
            "pluginType": "GEMINI",
        }});
        let answer = self.post(token, "loadCodeAssist", &body)?;
        let v: Value = serde_json::from_str(&answer).unwrap_or(Value::Null);
        let found = v
            .get("cloudaicompanionProject")
            .and_then(|p| p.as_str().or_else(|| p.get("id").and_then(Value::as_str)))
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(String::from);
        found
            .map(|p| (p, true))
            .ok_or_else(|| "no Gemini Code Assist project found: run gemini once".into())
    }
}

impl UsageSource for GeminiUsage {
    fn fetch(&self) -> Result<String, String> {
        self.check_auth_type()?;
        let token = self.token()?;
        let (project, discovered) = self.project(&token)?;
        let body = self.post(&token, "retrieveUserQuota", &json!({"project": project}))?;
        if discovered {
            *self.project.lock().unwrap_or_else(|e| e.into_inner()) = Some(project);
        }
        Ok(body)
    }

    fn parse(&self, body: &str) -> Result<Reading, String> {
        let model = self.model.lock().unwrap_or_else(|e| e.into_inner()).clone();
        parse_gemini_quota(body, model.as_deref())
    }

    fn set_model(&self, model: Option<&str>) {
        *self.model.lock().unwrap_or_else(|e| e.into_inner()) = model.map(String::from);
    }
}

#[cfg(test)]
#[path = "usage_gemini_tests.rs"]
mod tests;
