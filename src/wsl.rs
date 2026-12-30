//! Runs git inside WSL. Windows reads WSL files slowly, one by one, so for a project in WSL the
//! git over there lists and searches the files. Starting `wsl.exe` is slow too, which is why the
//! shells stay open and are used again.

use crate::files::wsl_path;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::{Duration, Instant};

/// How long a command may be silent.
const PATIENCE: Duration = Duration::from_secs(30);
/// WSL sometimes fails to start a program when the computer is very busy. A new try then works.
const START_PATIENCE: Duration = Duration::from_secs(3);
const START_TRIES: u32 = 5;
const START_PAUSE: Duration = Duration::from_millis(200);
/// How often a running command asks `stop`, and how long it may go on after that.
const STEP: Duration = Duration::from_millis(50);
const GRACE: Duration = Duration::from_millis(700);
const MAX_IDLE: usize = 2;

static IDLE: Mutex<Vec<(String, Shell)>> = Mutex::new(Vec::new());

struct Shell {
    process: Child,
    input: ChildStdin,
    output: Receiver<Vec<u8>>,
    /// Ends the output of each command. Nobody can guess it, so no file can contain it.
    mark: String,
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Shell {
    fn start(mut command: Command) -> Option<Self> {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(crate::git::CREATE_NO_WINDOW);
        }

        let mut process = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let input = process.stdin.take()?;
        let mut source = process.stdout.take()?;
        // With a limit, so that a command waits when its output is not needed so fast.
        let (sender, output) = sync_channel(64);
        let reader = std::thread::Builder::new().spawn(move || {
            let mut bytes = vec![0; 64 << 10];

            while let Ok(count @ 1..) = source.read(&mut bytes) {
                if sender.send(bytes[..count].to_vec()).is_err() {
                    break;
                }
            }
        });

        if reader.is_err() {
            let _ = process.kill();
            let _ = process.wait();
            return None;
        }

        let random = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), process.id());

        Some(Self {
            process,
            input,
            output,
            mark: format!("\nkilat-{random:016x} "),
        })
    }

    /// Runs a command and gives its output to `found`, piece by piece. Returns the exit code, or
    /// None when the shell does not answer or `stop` says true. The shell is of no use after that.
    fn run(
        &mut self,
        line: &str,
        patience: Duration,
        stop: &dyn Fn() -> bool,
        mut found: impl FnMut(&[u8]),
    ) -> Option<i32> {
        let mark = self.mark.trim();
        writeln!(self.input, "({line}) </dev/null; printf '\\n%s %d\\n' {mark} $?").ok()?;
        self.input.flush().ok()?;
        let finder = memchr::memmem::Finder::new(&self.mark);
        let started = Instant::now();
        let mut last = started;
        // What may be the start of the mark.
        let mut rest = Vec::new();

        loop {
            match self.output.recv_timeout(STEP) {
                Ok(bytes) => {
                    rest.extend(bytes);
                    last = Instant::now();
                }
                Err(RecvTimeoutError::Timeout) if last.elapsed() < patience => {}
                Err(_) => return None,
            }

            // A new shell costs time too, so a command that is nearly done may finish.
            if started.elapsed() > GRACE && stop() {
                return None;
            }

            if let Some(end) = finder.find(&rest) {
                let code = &rest[end + self.mark.len()..];

                // The code can arrive later than the mark.
                if code.contains(&b'\n') {
                    let code = str::from_utf8(code).ok()?.trim().parse().ok()?;
                    found(&rest[..end]);

                    return Some(code);
                }

                continue;
            }

            let sure = rest.len().saturating_sub(self.mark.len());
            found(&rest[..sure]);
            rest.drain(..sure);
        }
    }
}

pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Runs a shell command in the folder `inside` of the distribution that has `place`. `found` gets
/// the output piece by piece. None when `place` is not in WSL or WSL does not answer.
pub fn stream(
    place: &Path,
    inside: &str,
    script: &str,
    stop: &dyn Fn() -> bool,
    found: impl FnMut(&[u8]),
) -> Option<i32> {
    let (distro, _) = wsl_path(place).filter(|_| cfg!(windows))?;
    let answers = |shell: &mut Shell| shell.run("true", START_PATIENCE, &|| false, |_| ()).is_some();
    let idle = || {
        let mut shells = IDLE.lock().unwrap();
        let at = shells.iter().position(|s| s.0 == distro)?;

        Some(shells.swap_remove(at).1)
    };
    // WSL may have ended since a shell was used, so each one has to answer first.
    let old = std::iter::from_fn(idle).find_map(|mut shell| answers(&mut shell).then_some(shell));
    let mut shell = match old {
        Some(shell) => shell,
        None => (0..START_TRIES).find_map(|i| {
            std::thread::sleep(START_PAUSE * i);
            let mut command = Command::new("wsl.exe");
            command.args(["-d", &distro, "--exec", "sh"]);
            let mut shell = Shell::start(command)?;

            answers(&mut shell).then_some(shell)
        })?,
    };
    let code = shell.run(
        &format!("cd {} && {script}", quote(inside)),
        PATIENCE,
        stop,
        found,
    )?;
    let mut shells = IDLE.lock().unwrap();

    if shells.len() < MAX_IDLE {
        shells.push((distro, shell));
    }

    Some(code)
}

/// The same with all the output at once.
pub fn run(place: &Path, inside: &str, script: &str) -> Option<(i32, Vec<u8>)> {
    let mut output = Vec::new();
    let code = stream(place, inside, script, &|| false, |bytes| {
        output.extend_from_slice(bytes)
    })?;

    Some((code, output))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn run(shell: &mut Shell, line: &str) -> Option<(i32, Vec<u8>)> {
        let mut output = Vec::new();
        let code = shell.run(line, PATIENCE, &|| false, |b| output.extend_from_slice(b))?;

        Some((code, output))
    }

    #[test]
    fn one_shell_answers_many_commands() {
        let mut shell = Shell::start(Command::new("sh")).unwrap();
        assert_eq!(run(&mut shell, "printf 'a\\0b'"), Some((0, b"a\0b".to_vec())));
        assert_eq!(run(&mut shell, "exit 3"), Some((3, Vec::new())));
        let odd = "it's $HOME; `ls` \"x\" \\";
        assert_eq!(
            run(&mut shell, &format!("printf %s {}", quote(odd))),
            Some((0, odd.into()))
        );
        let (code, output) = run(&mut shell, "head -c 300000 /dev/zero").unwrap();
        assert_eq!((code, output.len()), (0, 300_000));
        assert_eq!(
            run(&mut shell, "cat"),
            Some((0, Vec::new())),
            "a command cannot read the next one"
        );
    }

    #[test]
    fn output_arrives_while_the_command_runs_and_a_cancel_ends_it() {
        let mut shell = Shell::start(Command::new("sh")).unwrap();
        let enough = std::cell::Cell::new(false);
        let started = Instant::now();
        let long = "head -c 1000 /dev/zero; sleep 20";
        let code = shell.run(long, PATIENCE, &|| enough.get(), |bytes| {
            if !bytes.is_empty() {
                enough.set(true);
            }
        });
        assert_eq!(code, None);
        assert!(enough.get() && started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_dead_shell_is_noticed() {
        let mut shell = Shell::start(Command::new("true")).unwrap();
        shell.process.wait().unwrap();
        assert_eq!(run(&mut shell, "echo"), None);
    }
}
