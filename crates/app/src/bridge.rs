//! The way into the running window for agents: a socket that only this machine can reach and that asks
//! for a token which only programs of the same person can read.
//!
//! One JSON object per line. The first says who is there, `{"token": "...", "name": "..."}`. After
//! that each request `{"tool": "look", "args": {}}` gets one answer: `{"content": [...]}` or
//! `{"error": "..."}`.

use crate::host::Content;
use serde_json::{Value, json};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

/// How long a request waits for the window to look at it. A file dialog keeps the window busy.
const PATIENCE: Duration = Duration::from_secs(60);

const WAITING: u8 = 0;
const TAKEN: u8 = 1;
const CANCELLED: u8 = 2;

/// Something an agent wants done, for the window to answer.
pub struct Call {
    /// The agent's name.
    pub who: String,
    pub tool: String,
    pub args: Value,
    state: Arc<AtomicU8>,
    reply: mpsc::Sender<Value>,
}

impl Call {
    pub fn answer(self, result: Result<Vec<Content>, String>) {
        let _ = self.reply.send(to_json(result));
    }
}

#[derive(Default)]
struct Shared {
    closed: AtomicBool,
    agents: AtomicUsize,
}

pub struct Bridge {
    calls: mpsc::Receiver<Call>,
    shared: Arc<Shared>,
    port: u16,
    token: String,
    file: PathBuf,
}

fn session_file(home: &Path) -> PathBuf {
    home.join("session.json")
}

impl Bridge {
    /// Opens the door. `wake` is called when a request is there.
    pub fn start(wake: impl Fn() + Clone + Send + 'static, home: &Path) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        // The keys of a RandomState come from the system's random numbers.
        let token: String = (0..4).map(|_| format!("{:016x}", RandomState::new().build_hasher().finish())).collect();
        let file = session_file(home);
        let (send, calls) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let s = Arc::clone(&shared);
        let ours = token.clone();
        std::thread::Builder::new().name("agents".into()).spawn(move || {
            for stream in listener.incoming() {
                if s.closed.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(stream) = stream else { continue };
                let (send, s, wake, token) = (send.clone(), Arc::clone(&s), wake.clone(), token.clone());
                let _ = std::thread::Builder::new().name("agent".into()).spawn(move || serve(stream, &send, &s, &wake, &token));
            }
        })?;
        let bridge = Self { calls, shared, port, token: ours, file };
        bridge.claim()?;
        Ok(bridge)
    }

    fn is_ours(&self) -> bool {
        let there = std::fs::read_to_string(&self.file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
        there.is_some_and(|v| v["token"] == self.token.as_str())
    }

    /// Makes this window the one that agents find. With several open it is the one last worked in.
    pub fn claim(&self) -> io::Result<()> {
        if self.is_ours() {
            return Ok(());
        }
        let v = json!({"port": self.port, "token": self.token, "pid": std::process::id(), "version": env!("CARGO_PKG_VERSION")});
        std::fs::write(&self.file, v.to_string())
    }

    /// The next request, if there is one.
    #[must_use]
    pub fn next(&self) -> Option<Call> {
        while let Ok(c) = self.calls.try_recv() {
            // One that has been given up on must not happen later behind the agent's back.
            if c.state.compare_exchange(WAITING, TAKEN, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                return Some(c);
            }
        }
        None
    }

    /// How many agents are connected.
    #[must_use]
    pub fn agents(&self) -> usize {
        self.shared.agents.load(Ordering::Relaxed)
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Relaxed);
        // Wakes the listener so that it sees that.
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
        // Another window may have taken over.
        if self.is_ours() {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

fn serve(stream: TcpStream, calls: &mpsc::Sender<Call>, shared: &Shared, wake: &dyn Fn(), token: &str) {
    let _ = stream.set_nodelay(true);
    let Ok(mut out) = stream.try_clone() else { return };
    let mut say = |v: &Value| writeln!(out, "{v}").is_ok();
    let mut lines = BufReader::new(stream);
    // A stranger gets no chance to fill the memory.
    let _ = lines.get_ref().set_read_timeout(Some(Duration::from_secs(10)));
    let mut first = String::new();
    if io::Read::take(&mut lines, 1000).read_line(&mut first).is_err() {
        return;
    }
    let hello: Value = serde_json::from_str(&first).unwrap_or_default();
    if hello["token"] != token {
        say(&json!({"error": "wrong token"}));
        return;
    }
    let _ = lines.get_ref().set_read_timeout(None);
    // A check whether someone is here doesn't count as an agent.
    if hello["check"] == true {
        say(&json!({"ok": true}));
        return;
    }
    shared.agents.fetch_add(1, Ordering::Relaxed);
    wake();
    let who: String = hello["name"].as_str().unwrap_or("Agent").chars().take(40).collect();
    if say(&json!({"ok": true})) {
        for line in lines.lines() {
            let Ok(line) = line else { break };
            let answer = match serde_json::from_str::<Value>(&line) {
                Ok(v) => ask(calls, wake, &who, v),
                Err(e) => json!({"error": format!("not JSON: {e}")}),
            };
            if !say(&answer) {
                break;
            }
        }
    }
    shared.agents.fetch_sub(1, Ordering::Relaxed);
    wake();
}

fn ask(calls: &mpsc::Sender<Call>, wake: &dyn Fn(), who: &str, mut v: Value) -> Value {
    let (reply, answer) = mpsc::channel();
    let state = Arc::new(AtomicU8::new(WAITING));
    let call = Call {
        who: who.to_owned(),
        tool: v["tool"].as_str().unwrap_or_default().to_owned(),
        args: v["args"].take(),
        state: Arc::clone(&state),
        reply,
    };
    let gone = || json!({"error": "the window closed before it could answer"});
    if calls.send(call).is_err() {
        return gone();
    }
    wake();
    match answer.recv_timeout(PATIENCE) {
        Ok(v) => v,
        Err(mpsc::RecvTimeoutError::Disconnected) => gone(),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            if state.compare_exchange(WAITING, CANCELLED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                json!({"error": "the window is busy, perhaps with a file dialog that is open. Nothing was done; ask the person, or try again"})
            } else {
                // It has begun, so it will end.
                answer.recv().unwrap_or_else(|_| gone())
            }
        }
    }
}

// ---- The other end

fn session(home: &Path) -> Option<(u16, String)> {
    let text = std::fs::read_to_string(session_file(home)).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    Some((u16::try_from(v["port"].as_u64()?).ok()?, v["token"].as_str()?.to_owned()))
}

fn greet(home: &Path, hello: Value) -> Option<(BufReader<TcpStream>, TcpStream)> {
    let (port, token) = session(home)?;
    let at = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let mut out = TcpStream::connect_timeout(&at.into(), Duration::from_secs(2)).ok()?;
    let _ = out.set_nodelay(true);
    let mut hello = hello;
    hello["token"] = token.into();
    out.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    writeln!(out, "{hello}").ok()?;
    let mut lines = BufReader::new(out.try_clone().ok()?);
    let mut line = String::new();
    lines.read_line(&mut line).ok()?;
    let v: Value = serde_json::from_str(&line).ok()?;
    out.set_read_timeout(None).ok()?;
    (v["ok"] == true).then_some((lines, out))
}

/// Whether a window is open that agents can work in.
#[must_use]
pub fn is_running(home: &Path) -> bool {
    greet(home, json!({"check": true})).is_some()
}

/// A connection to the window.
pub struct Client {
    lines: BufReader<TcpStream>,
    out: TcpStream,
}

impl Client {
    #[must_use]
    pub fn connect(home: &Path, name: &str) -> Option<Self> {
        let (lines, out) = greet(home, json!({"name": name}))?;
        Some(Self { lines, out })
    }

    /// `None` when the window is gone.
    pub fn call(&mut self, tool: &str, args: &Value) -> Option<Result<Vec<Content>, String>> {
        writeln!(self.out, "{}", json!({"tool": tool, "args": args})).ok()?;
        let mut line = String::new();
        if self.lines.read_line(&mut line).ok()? == 0 {
            return None;
        }
        Some(from_json(&serde_json::from_str(&line).ok()?))
    }
}

// ---- Contents as JSON

fn to_json(result: Result<Vec<Content>, String>) -> Value {
    match result {
        Err(e) => json!({"error": e}),
        Ok(list) => {
            let list: Vec<Value> = list
                .into_iter()
                .map(|c| match c {
                    Content::Text(t) => json!({"text": t}),
                    Content::Png(b) => json!({"png": base64(&b)}),
                    Content::Base64Png(s) => json!({"png": s}),
                })
                .collect();
            json!({"content": list})
        }
    }
}

fn from_json(v: &Value) -> Result<Vec<Content>, String> {
    if let Some(e) = v["error"].as_str() {
        return Err(e.to_owned());
    }
    let one = |c: &Value| match (&c["text"], &c["png"]) {
        (Value::String(t), _) => Some(Content::Text(t.clone())),
        (_, Value::String(b)) => Some(Content::Base64Png(b.clone())),
        _ => None,
    };
    Ok(v["content"].as_array().into_iter().flatten().filter_map(one).collect())
}

/// Bytes as text, for pictures in JSON (RFC 4648).
#[must_use]
pub fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = u32::from(c[0]) << 16 | u32::from(*c.get(1).unwrap_or(&0)) << 8 | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            let letter = LETTERS[(n >> (18 - 6 * i) & 63) as usize];
            out.push(if i <= c.len() { char::from(letter) } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rooter-test-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn base64_as_in_the_rfc() {
        for (plain, coded) in
            [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")]
        {
            assert_eq!(base64(plain.as_bytes()), coded);
        }
    }

    #[test]
    fn a_request_is_answered() {
        let home = home("answer");
        let (woken, wait) = mpsc::channel();
        let bridge = Bridge::start(move || woken.send(()).unwrap_or_default(), &home).unwrap();
        assert!(is_running(&home));
        assert_eq!(bridge.agents(), 0, "a check is not an agent");
        let h = home.clone();
        let agent = std::thread::spawn(move || {
            let mut c = Client::connect(&h, "test").unwrap();
            let good = c.call("look", &json!({"view": "front"})).unwrap();
            let bad = c.call("run", &json!({})).unwrap();
            (good, bad)
        });
        let mut done = 0;
        while done < 2 {
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            while let Some(call) = bridge.next() {
                done += 1;
                assert_eq!(bridge.agents(), 1);
                assert_eq!(call.who, "test");
                if call.tool == "look" {
                    assert_eq!(call.args["view"], "front");
                    call.answer(Ok(vec![Content::Text("a\nb".into()), Content::Png(b"foo".to_vec())]));
                } else {
                    call.answer(Err("no".into()));
                }
            }
        }
        let (good, bad) = agent.join().unwrap();
        assert_eq!(good, Ok(vec![Content::Text("a\nb".into()), Content::Base64Png("Zm9v".into())]));
        assert_eq!(bad, Err("no".into()));
        // A second window takes over, and the first gets it back when it is worked in again.
        let port = |h: &Path| session(h).unwrap().0;
        let second = Bridge::start(|| {}, &home).unwrap();
        assert_eq!(port(&home), second.port);
        bridge.claim().unwrap();
        assert_eq!(port(&home), bridge.port);
        drop(second);
        assert!(is_running(&home), "only its own session file goes with a window");
        drop(bridge);
        assert!(!is_running(&home), "the session file goes with the window");
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn strangers_stay_out() {
        let home = home("stranger");
        let bridge = Bridge::start(|| {}, &home).unwrap();
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, bridge.port)).unwrap();
        writeln!(s, r#"{{"token": "guess"}}"#).unwrap();
        writeln!(s, r#"{{"tool": "run", "args": {{}}}}"#).unwrap();
        let mut answer = String::new();
        let _ = BufReader::new(s).read_line(&mut answer);
        assert!(answer.contains("wrong token"), "{answer}");
        assert!(bridge.next().is_none());
        drop(bridge);
        let _ = std::fs::remove_dir_all(home);
    }
}
