// Local acquisition only. This function cannot accept request data and is
// never called again once the caller starts sending a request.
use std::{
    io,
    time::{Duration, Instant},
};
pub const OPEN_BUDGET: Duration = Duration::from_secs(4);
const BUSY: i32 = 231; // ERROR_PIPE_BUSY
pub fn acquire<T>(
    budget: Duration,
    mut open: impl FnMut() -> io::Result<T>,
    mut wait: impl FnMut(Duration) -> io::Result<()>,
) -> io::Result<T> {
    let start = Instant::now();
    loop {
        match open() {
            Ok(pipe) => return Ok(pipe),
            Err(e) if e.raw_os_error() == Some(BUSY) => {
                let remaining = budget.saturating_sub(start.elapsed());
                if remaining.is_zero() {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "ERROR_PIPE_BUSY (231); connection wait expired",
                    ));
                }
                wait(remaining.min(Duration::from_millis(200)))?;
                if start.elapsed() >= budget {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "ERROR_PIPE_BUSY (231); connection wait expired",
                    ));
                }
                // WaitNamedPipe does not reserve an instance; another client
                // may acquire it first. Retry ONLY the connection open.
            }
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    #[test]
    fn busy_before_send_can_open_on_next_available_instance() {
        let opens = Cell::new(0);
        let waits = Cell::new(0);
        let result = acquire(
            Duration::from_secs(1),
            || {
                opens.set(opens.get() + 1);
                if opens.get() < 3 {
                    Err(io::Error::from_raw_os_error(231))
                } else {
                    Ok(42)
                }
            },
            |_| {
                waits.set(waits.get() + 1);
                Ok(())
            },
        );
        assert_eq!(result.unwrap(), 42);
        assert_eq!(opens.get(), 3);
        assert_eq!(waits.get(), 2);
    }
    #[test]
    fn permanently_busy_is_bounded_before_send() {
        let opens = Cell::new(0);
        let start = Instant::now();
        let result: io::Result<()> = acquire(
            Duration::from_millis(15),
            || {
                opens.set(opens.get() + 1);
                Err(io::Error::from_raw_os_error(231))
            },
            |wait| {
                assert!(wait <= Duration::from_millis(15));
                std::thread::sleep(wait);
                Ok(())
            },
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert_eq!(opens.get(), 1);
        assert!(start.elapsed() < Duration::from_secs(1));
    }
    #[test]
    fn other_open_and_wait_errors_never_retried() {
        for code in [2, 5, 109] {
            let opens = Cell::new(0);
            let result: io::Result<()> = acquire(
                Duration::from_secs(1),
                || {
                    opens.set(opens.get() + 1);
                    Err(io::Error::from_raw_os_error(code))
                },
                |_| panic!("never wait for other errors"),
            );
            assert_eq!(result.unwrap_err().raw_os_error(), Some(code));
            assert_eq!(opens.get(), 1);
        }
        let opens = Cell::new(0);
        let result: io::Result<()> = acquire(
            Duration::from_secs(1),
            || {
                opens.set(opens.get() + 1);
                Err(io::Error::from_raw_os_error(231))
            },
            |_| Err(io::Error::from_raw_os_error(2)),
        );
        assert_eq!(result.unwrap_err().raw_os_error(), Some(2));
        assert_eq!(opens.get(), 1);
    }
}
