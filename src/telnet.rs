use regex::bytes::Regex;
use std::{io, sync::LazyLock};
static LOGIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i-u)^\s*(?:(?:please\s+)?(?:enter|type)(?:\s+your)?\s+)?(?:call(?:sign)?|login|sign)\s*:\s*$").unwrap()
});
static PROMPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i-u)^[A-Z0-9/-]+\s+de\s+[A-Z0-9/-]+(?:\s+\d{1,2}-[A-Za-z]{3}-\d{4}\s+\d{2}:\d{2}(?::\d{2})?\s+UTC)?\s*>$").unwrap()
});
pub fn login(b: &[u8]) -> bool {
    LOGIN.is_match(b)
}
pub fn encode(mut b: Vec<u8>, newline: bool) -> Vec<u8> {
    if newline {
        b.extend(b"\r\n")
    }
    if !b.contains(&255) {
        return b;
    }
    let mut v = vec![];
    for x in b {
        v.push(x);
        if x == 255 {
            v.push(x)
        }
    }
    v
}
#[derive(Default)]
enum State {
    #[default]
    Data,
    Iac,
    Option,
    Sub,
    Escape,
}
#[derive(Default)]
pub struct Decoder {
    state: State,
    n: usize,
    pending: Vec<u8>,
    cr: bool,
    prompt: bool,
    pub interrupted: bool,
}
impl Decoder {
    pub fn feed(&mut self, chunk: &[u8], client: bool) -> io::Result<Vec<Vec<u8>>> {
        use State::*;
        let mut lines = vec![];
        for &byte in chunk {
            if !matches!(self.state, Data) {
                self.n += 1;
                if self.n > 65536 {
                    return Err(io::Error::other("Telnet sequence too long"));
                }
            }
            match self.state {
                Data if byte == 255 => {
                    self.n = 0;
                    self.state = Iac;
                    continue;
                }
                Data => (),
                Iac => {
                    self.state = match byte {
                        251..=254 => Option,
                        250 => Sub,
                        _ => Data,
                    };
                    if byte == 244 && client {
                        self.interrupted = true;
                        break;
                    }
                    if byte != 255 {
                        continue;
                    }
                }
                Option => {
                    self.state = Data;
                    continue;
                }
                Sub => {
                    if byte == 255 {
                        self.state = Escape
                    }
                    continue;
                }
                Escape => {
                    self.state = if byte == 240 { Data } else { Sub };
                    continue;
                }
            }
            if client && byte == 3 {
                self.interrupted = true;
                break;
            }
            if self.prompt {
                if matches!(byte, 9 | 32) {
                    continue;
                }
                self.prompt = false;
                if matches!(byte, 10 | 13) {
                    self.cr = byte == 13;
                    continue;
                }
            }
            if self.cr {
                self.cr = false;
                if matches!(byte, 0 | 10) {
                    continue;
                }
            }
            if matches!(byte, 10 | 13) {
                lines.push(std::mem::take(&mut self.pending));
                self.cr = byte == 13
            } else {
                self.pending.push(byte);
                if self.pending.len() > if client { 4096 } else { 65536 } {
                    return Err(io::Error::other("application line too long"));
                }
                if !client && byte == 62 && PROMPT.is_match(&self.pending) {
                    lines.push(std::mem::take(&mut self.pending));
                    self.prompt = true
                }
            }
        }
        Ok(lines)
    }
    pub fn take_login(&mut self) -> Option<Vec<u8>> {
        if login(&self.pending) {
            self.prompt = true;
            Some(std::mem::take(&mut self.pending))
        } else {
            None
        }
    }
}
