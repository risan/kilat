//! Runs git inside WSL. Windows reads WSL files slowly, one by one, so for a project in WSL the
//! git over there lists and searches the files. Starting `wsl.exe` is slow too, which is why the
//! shells stay open and are used again.

use crate::files::wsl_path;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

/// How long a command may be silent.
const PATIENCE: Duration = Duration::from_secs(30);
/// WSL sometimes fails to start a program when the computer is very busy. A new try then works.
const START_PATIENCE: Duration = Duration::from_secs(3);
const START_TRIES: usize = 3;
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
        let (sender, output) = channel();
        std::thread::spawn(move || {
            let mut bytes = vec![0; 64 << 10];

            while let Ok(count @ 1..) = source.read(&mut bytes) {
                if sender.send(bytes[..count].to_vec()).is_err() {
                    break;
                }
            }
        });
        let random = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), process.id());

        Some(Self {
            process,
            input,
            output,
            mark: format!("\nkilat-{random:016x} "),
        })
    }

    /// The exit code and the output of a command, or None when the shell does not answer.
    fn run(&mut self, line: &str, patience: Duration) -> Option<(i32, Vec<u8>)> {
        let mark = self.mark.trim();
        writeln!(self.input, "({line}) </dev/null; printf '\\n%s %d\\n' {mark} $?").ok()?;
        self.input.flush().ok()?;
        let finder = memchr::memmem::Finder::new(&self.mark);
        let mut output = Vec::new();

        loop {
            let from = output.len().saturating_sub(self.mark.len());
            output.extend(self.output.recv_timeout(patience).ok()?);

            if let Some(at) = finder.find(&output[from..]) {
                let end = from + at;

                // The code can arrive later than the mark.
                while !output[end + 1..].contains(&b'\n') {
                    output.extend(self.output.recv_timeout(patience).ok()?);
                }

                let code = str::from_utf8(&output[end + self.mark.len()..])
                    .ok()?
                    .trim()
                    .parse()
                    .ok()?;
                output.truncate(end);

                return Some((code, output));
            }
        }
    }
}

pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Runs git in a WSL folder. None when the folder is not in WSL or WSL does not answer.
pub fn git(folder: &Path, args: &[&str]) -> Option<(i32, Vec<u8>)> {
    let (_, inside) = wsl_path(folder)?;
    let args: Vec<String> = args.iter().map(|a| quote(a)).collect();

    run(folder, &inside, &format!("exec git {}", args.join(" ")))
}

/// Runs a shell command in the folder `inside` of the distribution that has `place`.
pub fn run(place: &Path, inside: &str, script: &str) -> Option<(i32, Vec<u8>)> {
    let (distro, _) = wsl_path(place).filter(|_| cfg!(windows))?;
    let idle = {
        let mut shells = IDLE.lock().unwrap();
        let at = shells.iter().position(|s| s.0 == distro);
        at.map(|at| shells.swap_remove(at).1)
    };
    let mut shell = match idle {
        Some(shell) => shell,
        None => (0..START_TRIES).find_map(|_| {
            let mut command = Command::new("wsl.exe");
            command.args(["-d", &distro, "--exec", "sh"]);
            let mut shell = Shell::start(command)?;

            shell.run("true", START_PATIENCE).map(|_| shell)
        })?,
    };
    let result = shell.run(&format!("cd {} && {script}", quote(inside)), PATIENCE)?;
    let mut shells = IDLE.lock().unwrap();

    if shells.len() < MAX_IDLE {
        shells.push((distro, shell));
    }

    Some(result)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn one_shell_answers_many_commands() {
        let mut shell = Shell::start(Command::new("sh")).unwrap();
        assert_eq!(shell.run("printf 'a\\0b'", PATIENCE), Some((0, b"a\0b".to_vec())));
        assert_eq!(shell.run("exit 3", PATIENCE), Some((3, Vec::new())));
        let odd = "it's $HOME; `ls` \"x\" \\";
        assert_eq!(
            shell.run(&format!("printf %s {}", quote(odd)), PATIENCE),
            Some((0, odd.into()))
        );
        let (code, output) = shell.run("head -c 300000 /dev/zero", PATIENCE).unwrap();
        assert_eq!((code, output.len()), (0, 300_000));
        assert_eq!(
            shell.run("cat", PATIENCE),
            Some((0, Vec::new())),
            "a command cannot read the next one"
        );
    }

    #[test]
    fn a_dead_shell_is_noticed() {
        let mut shell = Shell::start(Command::new("true")).unwrap();
        shell.process.wait().unwrap();
        assert_eq!(shell.run("echo", PATIENCE), None);
    }
}
