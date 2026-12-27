//! One Claude Code session, kept open for the whole interview.
//!
//! It uses the plan the person is already signed in to. It gets no tools: what
//! an interviewer says must never be able to do anything on this computer.

use crate::{Answerer, Part, Result};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

pub const MODEL: &str = "claude-sonnet-5-5";

pub struct Claude {
    child: Child,
    to: Option<ChildStdin>,
    from: BufReader<ChildStdout>,
    /// The last answer broke off, so what comes next cannot be trusted.
    broken: bool,
    folder: PathBuf,
}

/// Where Claude Code is, if it is installed.
pub fn find() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) { &["claude.exe", "claude.cmd"] } else { &["claude"] };
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)))
        .find(|p| p.is_file())
}

impl Claude {
    /// Starts the session. `instructions` holds the whole profile.
    pub fn start(instructions: &str) -> Result<Claude> {
        let program = find().ok_or("Claude Code is not installed")?;
        // An empty folder of its own, so no project settings or notes come along.
        let folder = std::env::temp_dir().join(format!("backstory-{}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        forget_old_folders();
        // In a file, because Windows cuts a program's arguments at a line break.
        std::fs::write(folder.join("instructions.txt"), instructions)?;
        let mut command = Command::new(program);
        command
            .args(["-p", "--model", MODEL, "--effort", "low"])
            .args([
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--include-partial-messages",
                "--verbose",
            ])
            .args(["--tools", "", "--setting-sources", "", "--strict-mcp-config", "--no-session-persistence"])
            .args(["--system-prompt-file", "instructions.txt"])
            .current_dir(&folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // no black window
        let mut child = command.spawn().map_err(|e| format!("Claude Code did not start: {e}"))?;
        let to = child.stdin.take();
        let from = BufReader::new(child.stdout.take().ok_or("Claude Code gives no answers")?);
        Ok(Claude {
            child,
            to,
            from,
            broken: false,
            folder,
        })
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }
}

impl Answerer for Claude {
    fn ask(&mut self, question: &str, hear: &mut dyn FnMut(Part)) -> Result<()> {
        let to = self.to.as_mut().filter(|_| !self.broken).ok_or("the session has ended")?;
        self.broken = true;
        writeln!(to, "{}", json!({"type": "user", "message": {"role": "user", "content": question}}))?;
        to.flush()?;
        let result = read_answer(&mut self.from, hear);
        // Claude has read them by now. A copy of someone's life must not stay behind.
        let _ = std::fs::remove_file(self.folder.join("instructions.txt"));
        self.broken = result.is_err();
        result?.map_or(Ok(()), |why| Err(why.into()))
    }

    fn open(&mut self) -> bool {
        !self.broken && matches!(self.child.try_wait(), Ok(None))
    }
}

/// Removes the empty folders of sessions that were closed by force.
fn forget_old_folders() {
    let own = format!("backstory-{}", std::process::id());
    for entry in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("backstory-") && name != own {
            let _ = std::fs::remove_dir(entry.path()); // only works on an empty one
        }
    }
}

/// Reads one answer from the lines Claude Code prints. `Some` is why Claude
/// could not answer; it can still take the next question. After an `Err` it cannot.
pub fn read_answer(from: &mut impl BufRead, hear: &mut dyn FnMut(Part)) -> Result<Option<String>> {
    let mut line = String::new();
    loop {
        line.clear();
        if from.read_line(&mut line)? == 0 {
            return Err("Claude Code closed. Check that you are signed in: run `claude` in a terminal.".into());
        }
        let Ok(event) = serde_json::from_str::<Value>(&line) else { continue };
        match event["type"].as_str() {
            Some("stream_event") => {
                if let Some(text) = event["event"]["delta"]["text"].as_str() {
                    hear(Part(text));
                }
            }
            // The interviewer's words reach Claude, so it must not be able to act.
            Some("system") if event["tools"].as_array().is_some_and(|tools| !tools.is_empty()) => {
                return Err("Claude Code started with tools, so Backstory did not use it. Update Claude Code and try again.".into());
            }
            Some("result") if event["is_error"] == true => {
                return Ok(Some(format!(
                    "Claude could not answer: {}",
                    event["result"].as_str().unwrap_or("no reason given")
                )));
            }
            Some("result") => return Ok(None),
            _ => {}
        }
    }
}

impl Drop for Claude {
    fn drop(&mut self) {
        // Closing its input ends the session. Killing it first would stop only
        // the launcher on Windows and leave the session itself running.
        self.to = None;
        for _ in 0..100 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
