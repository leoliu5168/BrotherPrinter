//! One connection to the scanner's port. After the machine's greeting it carries exactly the bytes
//! that a USB cable would.
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// A machine in deep sleep answers within this time; the driver itself asks again and again.
const CONNECT: Duration = Duration::from_secs(5);
/// `+OK 200` comes at once, `-NG 401` as well when another computer is scanning.
const GREETING: Duration = Duration::from_secs(5);
/// A read without data ends after this time. The driver polls and has its own time limits.
const POLL: Duration = Duration::from_millis(100);
const WRITE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// There is no connection.
    Closed,
    /// The machine hung up or cannot be reached.
    Lost,
    /// It is busy with another computer.
    Busy,
    Slow,
}

#[derive(Default)]
pub struct Link {
    stream: Mutex<Option<TcpStream>>,
}

impl Link {
    fn stream(&self) -> MutexGuard<'_, Option<TcpStream>> {
        self.stream.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_open(&self) -> bool {
        self.stream().is_some()
    }

    /// Does nothing when the link is open already.
    pub fn open(&self, to: SocketAddr) -> Result<(), Fault> {
        let mut slot = self.stream();
        if slot.is_none() {
            *slot = Some(connect(to)?);
        }
        Ok(())
    }

    pub fn close(&self) {
        // Dropping the stream closes it; the machine then takes the next computer.
        *self.stream() = None;
    }

    /// What has arrived, at most `buffer`. Nothing yet is no fault: the answer is 0 then.
    pub fn read(&self, buffer: &mut [u8]) -> Result<usize, Fault> {
        // Reading must not keep a cancel or close waiting, so it works on its own handle.
        let mut stream = {
            let slot = self.stream();
            let stream = slot.as_ref().ok_or(Fault::Closed)?;
            stream.try_clone().map_err(|_| Fault::Lost)?
        };
        if buffer.is_empty() {
            return Ok(0);
        }
        match stream.read(buffer) {
            Ok(0) => Err(Fault::Lost),
            Ok(n) => Ok(n),
            Err(e) if is_wait(e.kind()) => Ok(0),
            Err(_) => Err(Fault::Lost),
        }
    }

    pub fn write(&self, bytes: &[u8]) -> Result<(), Fault> {
        let mut slot = self.stream();
        let stream = slot.as_mut().ok_or(Fault::Closed)?;
        stream.write_all(bytes).map_err(|e| if is_wait(e.kind()) { Fault::Slow } else { Fault::Lost })
    }
}

fn is_wait(kind: ErrorKind) -> bool {
    matches!(kind, ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted)
}

fn connect(to: SocketAddr) -> Result<TcpStream, Fault> {
    let mut stream =
        TcpStream::connect_timeout(&to, CONNECT).map_err(|e| if is_wait(e.kind()) { Fault::Slow } else { Fault::Lost })?;
    let lost = |_| Fault::Lost;
    stream.set_nodelay(true).map_err(lost)?;
    stream.set_write_timeout(Some(WRITE)).map_err(lost)?;
    stream.set_read_timeout(Some(POLL)).map_err(lost)?;
    greeting(&mut stream)?;
    Ok(stream)
}

/// Reads up to the line end and no byte further: what follows belongs to the driver.
fn greeting(stream: &mut TcpStream) -> Result<(), Fault> {
    let end = Instant::now() + GREETING;
    let mut line = [0u8; 64];
    let mut len = 0;
    while let Some(place) = line.get_mut(len..len + 1) {
        match stream.read(place) {
            Ok(0) => return Err(Fault::Lost),
            Ok(_) if place == b"\n" => break,
            Ok(_) => len += 1,
            Err(e) if is_wait(e.kind()) && Instant::now() < end => {}
            Err(e) if is_wait(e.kind()) => return Err(Fault::Slow),
            Err(_) => return Err(Fault::Lost),
        }
    }
    if line.starts_with(b"+OK") {
        Ok(())
    } else {
        Err(Fault::Busy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn machine(talk: impl FnOnce(TcpStream) + Send + 'static) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || talk(listener.accept().unwrap().0));
        address
    }

    #[test]
    fn carries_bytes_both_ways_and_none_of_the_greeting() {
        let to = machine(|mut s| {
            // Greeting and first data in one packet.
            s.write_all(b"+OK 200\r\nabc").unwrap();
            let mut got = [0; 5];
            s.read_exact(&mut got).unwrap();
            thread::sleep(Duration::from_millis(250));
            s.write_all(&got).unwrap();
        });
        let link = Link::default();
        assert_eq!(link.read(&mut [0; 4]), Err(Fault::Closed));
        assert_eq!(link.write(b"x"), Err(Fault::Closed));
        link.open(to).unwrap();
        // Opening twice keeps the connection.
        link.open(to).unwrap();
        let mut buffer = [0; 2];
        assert_eq!((link.read(&mut buffer), &buffer), (Ok(2), b"ab"));
        assert_eq!((link.read(&mut buffer), buffer[0]), (Ok(1), b'c'));
        link.write(b"\x1bK\n12").unwrap();
        // Nothing yet: says so soon instead of blocking the service.
        let start = Instant::now();
        assert_eq!(link.read(&mut buffer), Ok(0));
        assert!(start.elapsed() < Duration::from_millis(240));
        let mut all = Vec::new();
        while all.len() < 5 {
            let mut part = [0; 64];
            let n = link.read(&mut part).unwrap();
            all.extend_from_slice(&part[..n]);
        }
        assert_eq!(all, b"\x1bK\n12");
        // The machine has hung up.
        assert_eq!(link.read(&mut [0; 8]), Err(Fault::Lost));
        link.close();
        assert!(!link.is_open());
    }

    #[test]
    fn a_busy_or_missing_machine_is_no_link() {
        let link = Link::default();
        let busy = machine(|mut s| s.write_all(b"-NG 401\r\n").unwrap());
        assert_eq!(link.open(busy), Err(Fault::Busy));
        let silent = machine(drop);
        assert_eq!(link.open(silent), Err(Fault::Lost));
        let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert_eq!(link.open(nobody), Err(Fault::Lost));
        assert!(!link.is_open());
    }

    #[test]
    fn closing_does_not_wait_for_a_reader() {
        let to = machine(|mut s| {
            s.write_all(b"+OK 200\r\n").unwrap();
            thread::sleep(Duration::from_secs(1));
        });
        let link = std::sync::Arc::new(Link::default());
        link.open(to).unwrap();
        let reader = {
            let link = link.clone();
            thread::spawn(move || while link.read(&mut [0; 8]) == Ok(0) {})
        };
        thread::sleep(Duration::from_millis(50));
        let start = Instant::now();
        link.close();
        assert!(start.elapsed() < Duration::from_millis(50));
        reader.join().unwrap();
        assert!(start.elapsed() < Duration::from_millis(300));
    }
}
