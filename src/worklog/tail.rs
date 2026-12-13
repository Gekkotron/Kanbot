//! A file's lines read from its end, newest first, a chunk at a time: only the part of
//! the file that the caller asks for is read, and no line over a cap is ever held whole.

use std::io::{self, Read, Seek, SeekFrom};

/// Reads `src` backwards in chunks of `chunk` bytes.
pub struct Tail<R> {
    src: R,
    /// Where the next chunk ends: everything from here on has been read.
    pos: u64,
    chunk: usize,
    max_line: usize,
    /// Whole lines found but not yet handed out, oldest first.
    ready: Vec<Vec<u8>>,
    /// The start of the file's earliest line read so far, whose beginning is not read yet.
    carry: Vec<u8>,
    /// The line being gathered is over `max_line`: its bytes are dropped until it starts.
    overlong: bool,
    read: u64,
}

impl<R: Read + Seek> Tail<R> {
    pub fn new(mut src: R, chunk: usize, max_line: usize) -> io::Result<Self> {
        let pos = src.seek(SeekFrom::End(0))?;
        Ok(Tail {
            src,
            pos,
            chunk: chunk.max(1),
            max_line,
            ready: Vec::new(),
            carry: Vec::new(),
            overlong: false,
            read: 0,
        })
    }

    /// Bytes read from the file so far.
    pub fn bytes_read(&self) -> u64 {
        self.read
    }

    /// Every line has been handed out.
    pub fn at_start(&self) -> bool {
        self.pos == 0 && self.ready.is_empty() && self.carry.is_empty()
    }

    /// The next line going back, without its `\n`; empty lines and lines over the cap
    /// are skipped. `None` once the start of the file is reached.
    pub fn next_line(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            if let Some(line) = self.ready.pop() {
                return Ok(Some(line));
            }
            if self.pos == 0 {
                let first = std::mem::take(&mut self.carry);
                let overlong = std::mem::replace(&mut self.overlong, false);
                return Ok((!overlong && !first.is_empty()).then_some(first));
            }
            self.read_chunk()?;
        }
    }

    fn read_chunk(&mut self) -> io::Result<()> {
        let n = (self.chunk as u64).min(self.pos);
        self.pos -= n;
        self.src.seek(SeekFrom::Start(self.pos))?;
        let mut buf = vec![0; n as usize];
        let got = read_full(&mut self.src, &mut buf)?;
        if got < buf.len() {
            // The file shrank after it was measured (truncated or rewritten): this chunk is
            // not all there, so the read ends here with the lines already gathered (T-586).
            self.read += got as u64;
            self.pos = 0;
            self.carry.clear();
            self.overlong = false;
            return Ok(());
        }
        self.read += n;
        let mut pieces = buf.split(|b| *b == b'\n');
        // The bytes before the chunk's first newline continue a line that starts earlier.
        let head = pieces.next().unwrap_or_default();
        let rest: Vec<&[u8]> = pieces.collect();
        if let Some((last, middle)) = rest.split_last() {
            let mut lines: Vec<Vec<u8>> = middle.iter().map(|l| l.to_vec()).collect();
            let tail_line = self.finish_carry(last);
            lines.extend(tail_line);
            lines.retain(|l| !l.is_empty() && l.len() <= self.max_line);
            self.ready = lines;
            self.carry.clear();
        }
        self.prepend(head);
        Ok(())
    }

    /// The line made of `start` and the carried bytes after it, unless it was too long.
    fn finish_carry(&mut self, start: &[u8]) -> Option<Vec<u8>> {
        if std::mem::replace(&mut self.overlong, false) {
            return None;
        }
        let mut line = Vec::with_capacity(start.len() + self.carry.len());
        line.extend_from_slice(start);
        line.append(&mut self.carry);
        Some(line)
    }

    /// Put `bytes` in front of the carried partial line, dropping it once over the cap.
    fn prepend(&mut self, bytes: &[u8]) {
        if self.overlong {
            return;
        }
        if self.carry.len() + bytes.len() > self.max_line {
            self.overlong = true;
            self.carry = Vec::new();
            return;
        }
        let mut joined = Vec::with_capacity(bytes.len() + self.carry.len());
        joined.extend_from_slice(bytes);
        joined.append(&mut self.carry);
        self.carry = joined;
    }
}

/// Reads into `buf` until it is full or the file ends: the bytes read.
fn read_full(src: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match src.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(k) => got += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

#[cfg(test)]
#[path = "tail_tests.rs"]
mod tests;
