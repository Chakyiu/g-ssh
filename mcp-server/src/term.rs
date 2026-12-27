//! Type a command into a live shell and read what it prints.

use std::time::{Duration, Instant};

use gssh::ssh::shell::ShellHandle;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const SETTLE: Duration = Duration::from_millis(400);
const MAX_OUTPUT: usize = 24_000;

pub async fn wait_until_ready(shell: &ShellHandle) -> Result<(), String> {
    for _ in 0..50 {
        if let Some(read) = shell.read_terminal().await {
            if prompt_ready(&read.text) {
                return Ok(());
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("The terminal did not become ready.".into())
}

pub async fn run_in_terminal(shell: ShellHandle, command: String) -> Result<String, String> {
    let command = command.trim().to_string();
    if command.is_empty() {
        return Err("The command is empty.".into());
    }
    let Some(start) = shell.read_terminal().await else {
        return Err("The terminal is closed. The command was not typed.".into());
    };
    if start.alt_screen {
        return Err(
            "A full-screen program is using the terminal. Leave it, then run the command again."
                .into(),
        );
    }
    let mut before = start.text;
    let mut prompt = last_nonempty_line(&before).to_string();
    if windows_prompt(&prompt).is_some_and(|line| line.typed) {
        cancel_windows_line(&shell).await;
        let Some(read) = shell.read_terminal().await else {
            return Err("The terminal closed while the command was running.".into());
        };
        if read.alt_screen {
            return Err(
                "The command took over the terminal. It is running there, and its screen is not sent back as text."
                    .into(),
            );
        }
        before = read.text;
        prompt = last_nonempty_line(&before).to_string();
    }
    shell
        .send_input(command_keystrokes(&command, &prompt))
        .await;
    let started = Instant::now();
    let mut last = before.clone();
    let mut stable_since = Instant::now();
    let mut saw_change = false;
    loop {
        tokio::time::sleep(Duration::from_millis(150)).await;
        let Some(read) = shell.read_terminal().await else {
            return Err("The terminal closed while the command was running.".into());
        };
        if read.alt_screen {
            return Err(
                "The command took over the terminal. It is running there, and its screen is not sent back as text."
                    .into(),
            );
        }
        if read.text != last {
            last = read.text;
            stable_since = Instant::now();
            saw_change = true;
        } else if saw_change
            && stable_since.elapsed() >= SETTLE
            && command_settled(&last, &prompt, &command)
        {
            return Ok(clip(&added(&before, &last)));
        }
        if started.elapsed() >= COMMAND_TIMEOUT {
            let mut output = added(&before, &last);
            if !output.ends_with('\n') && !output.is_empty() {
                output.push('\n');
            }
            output.push_str(
                "The command was still running in the terminal after 30 seconds. Send Ctrl+C if it should be stopped.",
            );
            return Ok(clip(&output));
        }
    }
}

struct WindowsPrompt {
    typed: bool,
}

/// `C:\Users\name>` and `PS C:\Users\name>`.
fn windows_prompt(line: &str) -> Option<WindowsPrompt> {
    let line = line.trim();
    let rest = line
        .strip_prefix("PS ")
        .map(str::trim_start)
        .unwrap_or(line);
    let mut chars = rest.chars();
    let drive = chars.next()?;
    if !drive.is_ascii_alphabetic() || chars.next() != Some(':') {
        return None;
    }
    let sep = chars.next()?;
    if sep != '\\' && sep != '/' {
        return None;
    }
    let after = chars.as_str();
    let gt = after.find('>')?;
    let typed = !after[gt + 1..].trim().is_empty();
    Some(WindowsPrompt { typed })
}

/// Unix shells get Ctrl+E then Ctrl+U so a half-typed line is dropped.
/// `cmd` and PowerShell insert those bytes as `^E^U`, so the command is typed
/// by itself. A half-typed Windows line is cancelled with Ctrl+C first.
fn command_keystrokes(command: &str, prompt_line: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(command.len() + 3);
    if windows_prompt(prompt_line).is_none() {
        bytes.extend_from_slice(b"\x05\x15");
    }
    bytes.extend_from_slice(command.as_bytes());
    bytes.push(b'\r');
    bytes
}

async fn cancel_windows_line(shell: &ShellHandle) {
    shell.send_input(vec![0x03]).await;
    let deadline = Instant::now() + Duration::from_millis(800);
    loop {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let Some(read) = shell.read_terminal().await else {
            return;
        };
        if windows_prompt(last_nonempty_line(&read.text)).is_some_and(|prompt| !prompt.typed) {
            return;
        }
        if Instant::now() >= deadline {
            return;
        }
    }
}

fn last_nonempty_line(text: &str) -> &str {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
}

fn prompt_ready(text: &str) -> bool {
    let line = last_nonempty_line(text);
    windows_prompt(line).is_some()
        || matches!(
            line.trim_end().chars().last(),
            Some('$' | '#' | '%' | '❯' | '>')
        )
}

fn prompt_mark(line: &str) -> Option<char> {
    let line = line.trim_end();
    let mark = line.chars().last()?;
    matches!(mark, '$' | '#' | '%' | '❯').then_some(mark)
}

fn command_settled(text: &str, prompt: &str, command: &str) -> bool {
    let last = last_nonempty_line(text).trim();
    let prompt = prompt.trim();
    let command = command.trim();
    if last.is_empty() {
        return false;
    }
    if !command.is_empty() && last.ends_with(command) && last != prompt {
        return false;
    }
    if last == prompt {
        return true;
    }
    if let (Some(_), Some(now)) = (windows_prompt(prompt), windows_prompt(last)) {
        if !now.typed {
            return true;
        }
    }
    match (prompt_mark(prompt), prompt_mark(last)) {
        (Some(before), Some(after)) => before == after,
        _ => false,
    }
}

fn added(before: &str, after: &str) -> String {
    if let Some(rest) = after.strip_prefix(before) {
        return rest.trim_start_matches(['\r', '\n']).to_string();
    }
    after.to_string()
}

fn clip(text: &str) -> String {
    if text.len() <= MAX_OUTPUT {
        text.to_string()
    } else {
        text[text.len() - MAX_OUTPUT..].to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_text_keeps_only_the_new_tail() {
        assert_eq!(added("prompt$", "prompt$ls\nfile"), "ls\nfile");
        assert_eq!(clip("abc"), "abc");
    }

    #[test]
    fn windows_prompts_do_not_get_unix_line_editing_keys() {
        assert!(windows_prompt(r"PS C:\Users\AI>").is_some());
        assert_eq!(
            command_keystrokes("Get-Content app.conf", r"PS C:\Users\AI>"),
            b"Get-Content app.conf\r"
        );
        assert_eq!(command_keystrokes("ls", "user@host:~$"), b"\x05\x15ls\r");
    }
}
