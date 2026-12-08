//! Native folder and file pickers (docs/BEHAVIOR.md, B.2.3): `osascript` on macOS, `zenity`
//! for folders on Linux. The dialog runs on the machine that serves the board.

use std::io;
use std::time::Duration;

use super::cmd::{Cmd, CmdSpec};

/// How long a person gets to choose.
pub const PICK_TIMEOUT: Duration = Duration::from_secs(300);

const FOLDER_SCRIPT: &str = "\
tell application \"Finder\" to activate
delay 0.1
try
  set f to choose folder with prompt \"Choose the project directory\"
  POSIX path of f
on error
  return \"\"
end try
";

const FILE_SCRIPT: &str = "\
on run argv
  try
    if (count of argv) > 0 then
      set defaultLoc to POSIX file (item 1 of argv)
      set f to choose file with prompt \"Choose the plan file\" of type {\"md\",\"markdown\",\"txt\"} default location defaultLoc
    else
      set f to choose file with prompt \"Choose the plan file\" of type {\"md\",\"markdown\",\"txt\"}
    end if
    POSIX path of f
  on error
    return \"\"
  end try
end run
";

/// What the person did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Chosen(String),
    Cancelled,
    TimedOut,
}

/// The picker cannot be used here (HTTP 501); the text is the response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsupported(pub String);

fn finish(run: io::Result<super::cmd::CmdOutput>, trim_slashes: bool) -> Result<Pick, Unsupported> {
    let out = run.map_err(|e| Unsupported(format!("native picker could not be started: {e}")))?;
    if out.timed_out {
        return Ok(Pick::TimedOut);
    }
    let path = out.stdout.trim();
    if path.is_empty() {
        return Ok(Pick::Cancelled);
    }
    let path = if trim_slashes {
        path.trim_end_matches('/').trim_end_matches('\\')
    } else {
        path
    };
    Ok(Pick::Chosen(path.to_string()))
}

/// Ask for a directory. `os` is `std::env::consts::OS`. A trailing `/` or `\` is dropped
/// (macOS answers `/path/to/dir/`).
pub fn pick_folder(cmd: &dyn Cmd, os: &str) -> Result<Pick, Unsupported> {
    let spec = match os {
        "macos" => CmdSpec::new("osascript").args(["-e", FOLDER_SCRIPT]),
        "linux" => CmdSpec::new("zenity").args([
            "--file-selection",
            "--directory",
            "--title=Choose the project directory",
        ]),
        other => {
            return Err(Unsupported(format!(
                "folder picker is not supported on {other}"
            )));
        }
    };
    let run = cmd.run(&spec.timeout(PICK_TIMEOUT));
    if os == "linux"
        && run
            .as_ref()
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        return Err(Unsupported(
            "Native picker requires 'zenity' on Linux. Enter the path manually or install zenity."
                .into(),
        ));
    }
    finish(run, true)
}

/// Ask for a plan file (macOS only), starting in `default_location` when given.
pub fn pick_file(cmd: &dyn Cmd, os: &str, default_location: &str) -> Result<Pick, Unsupported> {
    if os != "macos" {
        return Err(Unsupported(
            "file picker currently works only on macOS — enter the path manually".into(),
        ));
    }
    let mut spec = CmdSpec::new("osascript").args(["-e", FILE_SCRIPT]);
    if !default_location.is_empty() {
        spec = spec.arg(default_location);
    }
    finish(cmd.run(&spec.timeout(PICK_TIMEOUT)), false)
}

#[cfg(test)]
#[path = "picker_tests.rs"]
mod tests;
