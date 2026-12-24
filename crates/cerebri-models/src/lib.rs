//! Models that answer Cerebri's questions: through a plan the person already
//! has, with an API key, or on this Mac. Cerebri never reads the sign-in of
//! another program.

mod claude_code;
mod codex;
mod http;
pub mod keys;

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use cerebri_core::page::Failure;
use cerebri_core::{Model, Settings};
use serde_json::Value;

pub use claude_code::CLAUDE_CODE_SWITCH;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    /// The person's ChatGPT plan, through their own Codex.
    Codex,
    /// Their own Claude Code. See `CLAUDE_CODE_SWITCH`.
    ClaudeCode,
    Anthropic,
    OpenAi,
    /// Anything with an OpenAI-compatible address, such as Ollama.
    Local,
}

impl Provider {
    pub const ALL: [Provider; 5] = [
        Provider::Codex,
        Provider::ClaudeCode,
        Provider::Anthropic,
        Provider::OpenAi,
        Provider::Local,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Provider::Codex => "codex",
            Provider::ClaudeCode => "claude_code",
            Provider::Anthropic => "anthropic",
            Provider::OpenAi => "openai",
            Provider::Local => "local",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }

    pub fn needs_key(self) -> bool {
        matches!(self, Provider::Anthropic | Provider::OpenAi)
    }

    /// Whether it could be chosen now, and if not, why.
    pub async fn ready(self) -> Result<(), &'static str> {
        match self {
            Provider::Codex => codex::ready().await,
            Provider::ClaudeCode => claude_code::ready().await,
            _ if !self.needs_key() || keys::exists(self) => Ok(()),
            _ => Err("Needs an API key"),
        }
    }
}

/// The model that the settings ask for.
pub fn connect(settings: &Settings) -> Result<Option<Arc<dyn Model>>, String> {
    let Some(id) = &settings.provider else { return Ok(None) };
    let provider = Provider::from_id(id).ok_or("This provider is not known.")?;
    let model = settings.model.clone().filter(|m| !m.trim().is_empty());
    Ok(Some(match provider {
        Provider::Codex => Arc::new(codex::Codex::new(model)),
        Provider::ClaudeCode => Arc::new(claude_code::ClaudeCode { model }),
        Provider::Anthropic => Arc::new(http::Anthropic::new(model, key(provider)?)),
        Provider::OpenAi => Arc::new(http::Compatible::open_ai(model, key(provider)?)),
        Provider::Local => Arc::new(http::Compatible::at(
            settings.address.as_deref().unwrap_or("http://127.0.0.1:11434/v1"),
            model.ok_or("Enter the name of the model.")?,
        )?),
    }))
}

fn key(provider: Provider) -> Result<String, String> {
    keys::read(provider).ok_or_else(|| "The API key is missing from the Keychain.".into())
}

/// What Codex or Claude Code says is wrong, and what helps if that is known.
fn says(name: &str, sign_in: &str, why: Option<&str>) -> Failure {
    let why = why.unwrap_or_default().trim();
    let known = why.to_lowercase();
    let signed_out = ["401", "unauthorized", "not logged in", "log in", "/login", "sign in"];
    later(if signed_out.iter().any(|sign| known.contains(sign)) {
        format!(
            "{name} is not signed in. Run \u{201c}{sign_in}\u{201d} in Terminal, then try again."
        )
    } else if why.is_empty() {
        format!("{name} stopped without an answer and gave no reason. Try again.")
    } else {
        let why: String = why.chars().take(300).collect();
        format!("{name} could not answer. It says: {why}")
    })
}

fn not_installed(name: &str) -> Failure {
    Failure::Never(format!(
        "{name} is not installed on this Mac. Install it, or choose another model in Settings."
    ))
}

fn later(why: impl std::fmt::Display) -> Failure {
    Failure::Later(why.to_string())
}

/// Finds a program also when started from the Finder, where `PATH` is short.
fn program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::home_dir().unwrap_or_default();
    std::env::split_paths(&path)
        .chain([home.join(".local/bin"), "/opt/homebrew/bin".into(), "/usr/local/bin".into()])
        .map(|folder| folder.join(name))
        .find(|file| file.is_file())
}

/// Runs a short command and returns what it printed, if it went well.
async fn output(name: &str, args: &[&str]) -> Option<String> {
    let mut command = tokio::process::Command::new(program(name)?);
    command.args(args).stdin(Stdio::null()).kill_on_drop(true);
    let run = tokio::time::timeout(std::time::Duration::from_secs(15), command.output());
    let done = run.await.ok()?.ok()?;
    // Some commands speak on the one, some on the other.
    let text = if done.stdout.is_empty() { done.stderr } else { done.stdout };
    done.status.success().then(|| String::from_utf8_lossy(&text).into_owned())
}

/// Reads the JSON object in an answer, also between code fences.
fn read_json(text: &str) -> Result<Value, Failure> {
    let inner = text.find('{').zip(text.rfind('}')).filter(|(a, b)| a < b);
    inner
        .and_then(|(a, b)| serde_json::from_str(&text[a..=b]).ok())
        .ok_or_else(|| later("The model did not answer in the form Cerebri asked for. Try again, or choose another model in Settings."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(failure: Failure) -> String {
        match failure {
            Failure::Later(why) | Failure::Never(why) => why,
        }
    }

    #[test]
    fn a_program_that_fails_says_what_helps() {
        let codex = |why| told(says("Codex", "codex login", why));
        for signed_out in ["unexpected status 401 Unauthorized", "Not logged in"] {
            assert!(codex(Some(signed_out)).contains("codex login"), "{signed_out}");
        }
        let limit = "You've hit your usage limit. Try again at 3 PM.";
        assert!(codex(Some(limit)).ends_with(limit));
        assert!(codex(None).contains("gave no reason"));
    }
}
