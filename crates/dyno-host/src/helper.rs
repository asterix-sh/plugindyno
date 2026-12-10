use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::{Audio, Error, Event, Result};

const STDERR_LINES_KEPT: usize = 40;

enum Incoming {
    Answer(Value, Option<Audio>),
    Closed,
    Broken(String),
}

/// One running `dyno-host` process. Dropping it stops the process.
pub struct Helper {
    child: Child,
    stdin: ChildStdin,
    answers: Receiver<Incoming>,
    events: Option<Receiver<Event>>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    next_seq: u64,
    dead: bool,
}

/// Where the helper is: `DYNO_HOST` if set, else beside the running program, else this repository's own build.
pub fn find_helper() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("DYNO_HOST") {
        return Some(PathBuf::from(path));
    }

    let name = if cfg!(windows) { "dyno-host.exe" } else { "dyno-host" };

    if let Some(beside) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join(name)))
        && beside.is_file()
    {
        return Some(beside);
    }

    let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/host/dyno-host_artefacts");
    ["Release", "RelWithDebInfo", "Debug"]
        .iter()
        .map(|config| built.join(config).join(name))
        .find(|path| path.is_file())
}

impl Helper {
    pub fn start(path: &Path) -> Result<Self> {
        let mut child = Command::new(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|source| Error::Spawn {
                path: path.display().to_string(),
                source,
            })?;

        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");

        let stderr_tail = Arc::new(Mutex::new(VecDeque::new()));
        let tail = Arc::clone(&stderr_tail);
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(std::result::Result::ok) {
                let mut tail = tail.lock().unwrap();
                if tail.len() == STDERR_LINES_KEPT {
                    tail.pop_front();
                }
                tail.push_back(line);
            }
        });

        let (sender, answers) = channel();
        let (event_sender, events) = channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let incoming = read_answer(&mut reader);
                // What the plugin did by itself goes to whoever took the events; nobody may have.
                if let Incoming::Answer(line, None) = &incoming
                    && let Some(event) = Event::from_line(line)
                {
                    let _ = event_sender.send(event);
                    continue;
                }
                let last = !matches!(incoming, Incoming::Answer(..));
                if sender.send(incoming).is_err() || last {
                    return;
                }
            }
        });

        Ok(Self {
            child,
            stdin,
            answers,
            events: Some(events),
            stderr_tail,
            next_seq: 1,
            dead: false,
        })
    }

    /// Sends one command and waits up to `timeout` for its answer. A crash, a hang or a refusal is an error; after a
    /// crash or a hang the helper is gone and every later call fails the same way.
    pub fn request(
        &mut self,
        mut request: Value,
        audio: Option<&Audio>,
        timeout: Duration,
    ) -> Result<(Value, Option<Audio>)> {
        let command = request["cmd"].as_str().unwrap_or("?").to_owned();

        if self.dead {
            return Err(Error::Protocol(format!(
                "\"{command}\" sent to a helper that has already stopped"
            )));
        }

        let seq = self.next_seq;
        self.next_seq += 1;
        request["seq"] = json!(seq);

        if let Some(audio) = audio {
            request["audio"] = json!({ "channels": audio.channels, "frames": audio.frames });
        }

        if self.send(&request, audio).is_err() {
            return Err(self.crashed(&command));
        }

        match self.answers.recv_timeout(timeout) {
            Ok(Incoming::Answer(answer, audio)) => {
                if answer["seq"] != json!(seq) {
                    return Err(Error::Protocol(format!("asked {seq}, answered {}", answer["seq"])));
                }

                if answer["ok"] == json!(true) {
                    Ok((answer, audio))
                } else {
                    Err(Error::Refused(
                        answer["error"]
                            .as_str()
                            .unwrap_or("refused, no reason given")
                            .to_owned(),
                    ))
                }
            }
            Ok(Incoming::Broken(why)) => {
                self.stop();
                Err(Error::Protocol(why))
            }
            Ok(Incoming::Closed) | Err(RecvTimeoutError::Disconnected) => Err(self.crashed(&command)),
            Err(RecvTimeoutError::Timeout) => {
                self.stop();
                Err(Error::TimedOut {
                    command,
                    after: timeout,
                })
            }
        }
    }

    fn send(&mut self, request: &Value, audio: Option<&Audio>) -> std::io::Result<()> {
        let mut bytes = serde_json::to_vec(request)?;
        bytes.push(b'\n');

        if let Some(audio) = audio {
            bytes.reserve(audio.samples.len() * 4);
            for s in &audio.samples {
                bytes.extend_from_slice(&s.to_le_bytes());
            }
        }

        self.stdin.write_all(&bytes)?;
        self.stdin.flush()
    }

    fn crashed(&mut self, command: &str) -> Error {
        self.dead = true;
        let status = match self.child.wait() {
            Ok(status) => describe_exit(status),
            Err(e) => format!("could not read how it ended: {e}"),
        };

        // The stderr reader may still be draining the last lines.
        thread::sleep(Duration::from_millis(50));
        let stderr_tail = self.stderr_tail.lock().unwrap().iter().cloned().collect();
        Error::Crashed {
            command: command.to_owned(),
            status,
            stderr_tail,
        }
    }

    fn stop(&mut self) {
        self.dead = true;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// What the plugin does by itself, such as a parameter moved in its own window, from now on. There is one
    /// stream: the first caller takes it.
    pub fn take_events(&mut self) -> Option<Receiver<Event>> {
        self.events.take()
    }

    /// The helper's last lines on stderr, where plugins write too.
    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr_tail.lock().unwrap().iter().cloned().collect()
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        if !self.dead {
            let _ = self.send(&json!({ "cmd": "quit" }), None);
            for _ in 0..50 {
                if let Ok(Some(_)) = self.child.try_wait() {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        self.stop();
    }
}

fn read_answer(reader: &mut impl BufRead) -> Incoming {
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) | Err(_) => return Incoming::Closed,
        Ok(_) => {}
    }

    let answer: Value = match serde_json::from_str(&line) {
        Ok(v) => v,
        Err(e) => return Incoming::Broken(format!("an answer was not JSON ({e}): {}", line.trim())),
    };

    let header = &answer["audio"];
    if header.is_null() {
        return Incoming::Answer(answer, None);
    }

    let (Some(channels), Some(frames)) = (header["channels"].as_u64(), header["frames"].as_u64()) else {
        return Incoming::Broken(format!("an audio header without sizes: {header}"));
    };

    let (channels, frames) = (channels as usize, frames as usize);
    let mut bytes = vec![0u8; channels * frames * 4];
    if reader.read_exact(&mut bytes).is_err() {
        return Incoming::Closed;
    }

    let samples = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    Incoming::Answer(
        answer,
        Some(Audio {
            channels,
            frames,
            samples,
        }),
    )
}

#[cfg(unix)]
fn describe_exit(status: std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (_, Some(signal)) => format!("killed by signal {signal}{}", signal_name(signal)),
        (Some(code), _) => format!("exit code {code}"),
        _ => status.to_string(),
    }
}

#[cfg(not(unix))]
fn describe_exit(status: std::process::ExitStatus) -> String {
    status.to_string()
}

#[cfg(unix)]
fn signal_name(signal: i32) -> &'static str {
    match signal {
        4 => ", an illegal instruction",
        6 => ", an abort",
        10 => ", a bus error",
        11 => ", a segmentation fault",
        _ => "",
    }
}
