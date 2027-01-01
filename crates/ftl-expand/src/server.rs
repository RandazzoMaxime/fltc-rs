//! The running program of a crate of procedural macros. It answers in the order in which it was
//! asked, so more than one call may be on its way.
//!
//! There is no thread that takes the answers: the memory that a thread needs would be given back with
//! all else that loading took. Instead, what is on its way always fits into the pipe to the program,
//! so that writing never waits for a program that waits for us.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

/// What a macro answered: text, the tokens that its spans say, and how many tokens it was given.
pub struct Answer {
    pub text: String,
    pub spans: Vec<u32>,
    pub count: Option<usize>,
}

/// What a pipe of Linux holds at least, less some room.
const PIPE: usize = 60_000;

/// A call that was made ahead: the tree, the item and the macro.
pub type Ahead = (u32, u32, u32);

pub struct Server {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    /// The crate whose environment it has.
    pub krate: usize,
    /// The calls whose answers did not come yet, in order, with the size of each.
    sent: VecDeque<(Option<Ahead>, usize)>,
    /// The size of them all.
    pending: usize,
    /// Answers that came before they were asked for.
    ready: HashMap<Ahead, Answer>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_answer(output: &mut BufReader<ChildStdout>) -> std::io::Result<Answer> {
    let mut line = String::new();
    // Macros may print, too.
    while !line.starts_with("=ftlr ") {
        line.clear();
        if output.read_line(&mut line)? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
    }
    let sizes: Vec<usize> = line.split_whitespace().skip(1).filter_map(|n| n.parse().ok()).collect();
    let [Some(&text), Some(&spans)] = [sizes.first(), sizes.get(1)] else { return Err(std::io::ErrorKind::InvalidData.into()) };
    let mut text = vec![0; text];
    output.read_exact(&mut text)?;
    let mut bytes = vec![0; spans * 4];
    output.read_exact(&mut bytes)?;
    let text = String::from_utf8(text).map_err(|_| std::io::ErrorKind::InvalidData)?;
    let spans = bytes.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
    Ok(Answer { text, spans, count: sizes.get(2).copied() })
}

impl Server {
    pub fn start(program: &Path) -> Result<Server, String> {
        let mut child = Command::new(program).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e| format!("{}: {e}", program.display()))?;
        let (input, output) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        Ok(Server { child, input, output, krate: usize::MAX, sent: VecDeque::new(), pending: 0, ready: HashMap::new() })
    }
    /// Whether a message of this size may be sent before the answers to others were taken.
    pub fn has_room(&self, size: usize) -> bool {
        self.pending + size <= PIPE
    }
    /// Sends a message that ends with a call.
    pub fn send(&mut self, message: &[u8], ahead: Option<Ahead>) -> std::io::Result<()> {
        // The program takes all of a message once it has answered the others.
        while ahead.is_none() && !self.sent.is_empty() && !self.has_room(message.len()) {
            self.receive()?;
        }
        self.input.write_all(message)?;
        self.input.flush()?;
        self.pending += message.len();
        self.sent.push_back((ahead, message.len()));
        Ok(())
    }
    pub fn has(&self, call: Ahead) -> bool {
        self.ready.contains_key(&call) || self.sent.iter().any(|s| s.0 == Some(call))
    }
    /// Takes the next answer, and gives it back if it was not made ahead.
    fn receive(&mut self) -> std::io::Result<(Option<Ahead>, Option<Answer>)> {
        let (of, size) = self.sent.pop_front().ok_or(std::io::ErrorKind::NotFound)?;
        let answer = read_answer(&mut self.output)?;
        self.pending -= size;
        Ok(match of {
            Some(c) => {
                self.ready.insert(c, answer);
                (of, None)
            }
            None => (None, Some(answer)),
        })
    }
    /// The answer to a call that was made ahead, or with `None` to the last one.
    pub fn answer(&mut self, call: Option<Ahead>) -> std::io::Result<Answer> {
        loop {
            if let Some(a) = call.and_then(|c| self.ready.remove(&c)) {
                return Ok(a);
            }
            if let (None, Some(a)) = self.receive()?
                && call.is_none()
            {
                return Ok(a);
            }
        }
    }
}
