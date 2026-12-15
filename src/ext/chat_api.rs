//! A chat completions API (Groq, NVIDIA) as a reviewer. It only reads the diff the runner
//! hands over, so it never fixes. `curl` runs through [`Cmd`]; the API key lives only in a
//! 0600 config file that is removed after the call.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::Cmd;
use super::agent::{
    Agent, AgentError, AgentOut, ReviewReq, chat_system_prompt, chat_user_prompt, head, json_in,
    tail,
};
use super::chat_api_http as http;
use super::cmd::CmdSpec;
use crate::domain::provider::{Provider, key_is_safe};
use crate::review::clock::Clock;

const CLAUDE_MD_KEPT: usize = 4000;
const MAX_CALLS: u32 = 3;
const CURL_MAX_TIME: &str = "300";

pub struct ChatApi<'a> {
    cmd: &'a dyn Cmd,
    provider: Provider,
    key: Option<String>,
    model: String,
    clock: &'a dyn Clock,
}

/// Removes the file when dropped, so the key never outlives the call.
struct Remove(PathBuf);

impl Drop for Remove {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn write_cfg(path: &Path, key: &str) -> std::io::Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    writeln!(f, "header = \"Authorization: Bearer {key}\"")?;
    writeln!(f, "header = \"Content-Type: application/json\"")
}

impl<'a> ChatApi<'a> {
    pub fn new(
        cmd: &'a dyn Cmd,
        provider: Provider,
        key: Option<String>,
        model: String,
        clock: &'a dyn Clock,
    ) -> Self {
        ChatApi {
            cmd,
            provider,
            key: key.filter(|k| !k.trim().is_empty()),
            model,
            clock,
        }
    }

    fn request_body(&self, req: &ReviewReq) -> String {
        let rules = fs::read_to_string(req.wt.join("CLAUDE.md")).unwrap_or_default();
        let rules = head(rules.trim(), CLAUDE_MD_KEPT);
        let rules = if rules.is_empty() {
            String::new()
        } else {
            format!("Repository rules (CLAUDE.md):\n{rules}\n\n")
        };
        json!({
            "model": self.model,
            "messages": [
                {"role": "system", "content": chat_system_prompt(req.rereview.is_some())},
                {"role": "user", "content": chat_user_prompt(
                    req.pr_url, &rules, req.diff, req.rereview.as_ref())},
            ],
            "response_format": {"type": "json_object"},
        })
        .to_string()
    }

    /// The `Limited` text of a 429 the runner will not wait out.
    fn limit_text(headers: &str, after: Option<f64>) -> String {
        match (after, http::reset_hint(headers)) {
            (Some(s), _) => format!("rate limited, retry in {} s", s.ceil()),
            (None, Some(h)) => format!("rate limited, {h}"),
            (None, None) => "rate limited".to_string(),
        }
    }

    fn answer(&self, body: &str, stderr: String) -> AgentOut {
        let content = serde_json::from_str::<Value>(body).ok().and_then(|v| {
            v.pointer("/choices/0/message/content")
                .and_then(Value::as_str)
                .map(String::from)
        });
        let text = content.as_deref().unwrap_or(body);
        let value = match (content.as_deref().and_then(json_in), &content) {
            (Some(v), _) => {
                json!({"is_error": false, "result": head(text, 300), "structured_output": v})
            }
            _ => {
                let raw = head(text.trim(), 300);
                let raw = if raw.is_empty() {
                    "no output".to_string()
                } else {
                    raw
                };
                json!({"is_error": true, "result": raw})
            }
        };
        AgentOut {
            value,
            rc: Some(0),
            stderr,
        }
    }
}

impl Agent for ChatApi<'_> {
    fn provider(&self) -> Provider {
        self.provider
    }

    fn review(&self, req: &ReviewReq) -> Result<AgentOut, AgentError> {
        let name = self.provider.name();
        let (Some(url), Some(env)) = (self.provider.api_url(), self.provider.key_env()) else {
            return Err(AgentError::Spawn(format!("{name} is not a chat API")));
        };
        let Some(key) = &self.key else {
            return Err(AgentError::Rejected(format!(
                "no API key: set it in Settings or {env}"
            )));
        };
        if !key_is_safe(key) {
            return Err(AgentError::Rejected(
                "the API key has spaces, quotes or control characters: set it again in Settings"
                    .into(),
            ));
        }
        let stem = req.stem();
        let dir = req.run_dir;
        let (req_file, cfg, body_file, hdr_file) = (
            dir.join(format!("{stem}.req")),
            dir.join(format!("curl-{}.cfg", req.n)),
            dir.join(format!("{stem}.json")),
            dir.join(format!("{stem}.headers")),
        );
        fs::write(&req_file, self.request_body(req))
            .map_err(|e| AgentError::Spawn(format!("cannot write request: {e}")))?;
        let mut calls = 0;
        loop {
            calls += 1;
            let _guard = Remove(cfg.clone());
            write_cfg(&cfg, key)
                .map_err(|e| AgentError::Spawn(format!("cannot write curl config: {e}")))?;
            let spec = CmdSpec::new("curl")
                .args(["-sS", "--max-time", CURL_MAX_TIME, "-K"])
                .arg(&cfg)
                .arg("-o")
                .arg(&body_file)
                .arg("-D")
                .arg(&hdr_file)
                .args(["-w", "%{http_code}", "--data-binary"])
                .arg(format!("@{}", req_file.display()))
                .arg(url)
                .timeout(Duration::from_secs(330));
            let out = self
                .cmd
                .run(&spec)
                .map_err(|e| AgentError::Network(format!("{name}: {e}")))?;
            if out.timed_out {
                return Err(AgentError::Timeout);
            }
            if out.code != Some(0) {
                let why = tail(out.stderr.trim(), 200);
                return Err(AgentError::Network(if why.is_empty() {
                    format!("{name}: curl failed")
                } else {
                    why
                }));
            }
            let _ = fs::write(dir.join(format!("{stem}.log")), &out.stderr);
            let body = fs::read_to_string(&body_file).unwrap_or_default();
            let headers = fs::read_to_string(&hdr_file).unwrap_or_default();
            let Some(code) = http::status(&out.stdout) else {
                return Err(AgentError::Network(format!("{name}: no HTTP status")));
            };
            if http::too_large(code, &body) {
                return Err(AgentError::TooLarge(http::message(&body)));
            }
            if let Some(generated) = http::json_validate_failed(code, &body) {
                // A verdict with a slip around it is still a verdict; a generation cut off
                // inside the findings is not, even when its first finding parses alone.
                if json_in(&generated)
                    .is_some_and(|v| v.get("findings").is_some_and(Value::is_array))
                {
                    let reply = json!({"choices": [{"message": {"content": generated}}]});
                    return Ok(self.answer(&reply.to_string(), tail(&out.stderr, 2000)));
                }
                if calls < MAX_CALLS {
                    continue;
                }
                // Transient (A.2.8): the review is retried later rather than left blocked.
                return Err(AgentError::Network(format!(
                    "{name}: no valid JSON from the model after {calls} tries (json_validate_failed)"
                )));
            }
            match code {
                200 => return Ok(self.answer(&body, tail(&out.stderr, 2000))),
                401 | 403 => return Err(AgentError::Rejected(format!("HTTP {code}"))),
                429 => {
                    let after = http::retry_after(&headers);
                    match after {
                        Some(s) if s <= http::MAX_WAIT_SECS && calls < MAX_CALLS => {
                            self.clock.sleep(s);
                        }
                        _ => {
                            return Err(AgentError::Limited(Self::limit_text(&headers, after)));
                        }
                    }
                }
                500..=599 => return Err(AgentError::Network(format!("{name}: HTTP {code}"))),
                _ => {
                    let msg = format!("HTTP {code}: {}", http::message(&body));
                    return Ok(AgentOut {
                        value: json!({"is_error": true, "result": msg}),
                        rc: Some(0),
                        stderr: String::new(),
                    });
                }
            }
        }
    }

    fn fix(
        &self,
        _wt: &Path,
        _brief: &str,
        _coauthor: &str,
        _run_dir: &Path,
        _n: u32,
    ) -> Result<AgentOut, AgentError> {
        Err(AgentError::Spawn(format!(
            "{} cannot fix code",
            self.provider.name()
        )))
    }

    fn wants_diff(&self) -> bool {
        true
    }
}

#[cfg(test)]
#[path = "chat_api_tests.rs"]
mod tests;
