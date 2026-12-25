//! The session owns one pseudoconsole. A close consumes its handle even
//! on failure, since retrying with a possibly freed HPCON is unsafe.
use crate::Size;
use parking_lot::Mutex;
use std::{io, sync::Arc};

pub(crate) trait ConsoleOs: Send + Sync + 'static {
    type End;
    fn create(
        &self,
        size: Size,
        input: &Self::End,
        output: &Self::End,
        flags: u32,
    ) -> io::Result<isize>;
    fn resize(&self, handle: isize, size: Size) -> io::Result<()>;
    fn close(&self, handle: isize) -> io::Result<()>;
}

pub(crate) struct Console<O: ConsoleOs> {
    os: Arc<O>,
    handle: Mutex<Option<isize>>,
}

impl<O: ConsoleOs> Console<O> {
    // The console's pipe ends go before launch. The launch closure owns
    // the host ends so failure drops them before a potentially blocking close.
    pub(crate) fn start<T>(
        os: Arc<O>,
        size: Size,
        input: O::End,
        output: O::End,
        flags: u32,
        launch: impl FnOnce(isize) -> io::Result<T>,
    ) -> io::Result<(Self, T)> {
        let handle = os.create(size.clamped(), &input, &output, flags)?;
        drop(input);
        drop(output);
        let console = Self {
            os,
            handle: Mutex::new(Some(handle)),
        };
        match launch(handle) {
            Ok(child) => Ok((console, child)),
            Err(error) => {
                if let Err(e) = console.close() {
                    log::warn!("term.close: startup cleanup failed: {e}");
                }
                Err(error)
            }
        }
    }

    pub(crate) fn resize(&self, size: Size) -> io::Result<()> {
        let guard = self.handle.lock();
        match *guard {
            Some(h) => self.os.resize(h, size.clamped()),
            None => Ok(()),
        }
    }

    pub(crate) fn close(&self) -> io::Result<()> {
        // Wait out an in-flight resize, then release the lock before draining.
        let handle = self.handle.lock().take();
        match handle {
            Some(h) => self.os.close(h),
            None => Ok(()),
        }
    }
}

impl<O: ConsoleOs> Drop for Console<O> {
    fn drop(&mut self) {
        if let Some(h) = self.handle.get_mut().take() {
            log::warn!("term.close: pseudoconsole dropped open");
            let os = self.os.clone();
            let close = move || {
                if let Err(e) = os.close(h) {
                    log::warn!("term.close: {e}");
                }
            };
            if std::thread::Builder::new()
                .name("xiu-pty-closer".into())
                .spawn(close.clone())
                .is_err()
            {
                close();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Debug, PartialEq)]
    enum Call {
        Create(Size, u32),
        Resize(isize, Size),
        Close(isize),
    }
    use Call::*;

    struct Fake {
        id: isize,
        calls: Mutex<Vec<Call>>,
        console: Mutex<std::sync::Weak<Console<Fake>>>,
    }
    impl ConsoleOs for Fake {
        type End = u8;
        fn create(&self, size: Size, i: &u8, o: &u8, flags: u32) -> io::Result<isize> {
            assert_eq!((*i, *o), (3, 6));
            self.calls.lock().push(Create(size, flags));
            if self.id == 0 {
                Err(io::ErrorKind::PermissionDenied.into())
            } else {
                Ok(self.id)
            }
        }
        fn resize(&self, h: isize, size: Size) -> io::Result<()> {
            // A racing close cannot take the handle during the OS call.
            let console = self.console.lock().upgrade().unwrap();
            assert!(console.handle.try_lock().is_none());
            self.calls.lock().push(Resize(h, size));
            if size.rows == 500 {
                Err(io::ErrorKind::InvalidInput.into())
            } else {
                Ok(())
            }
        }
        fn close(&self, h: isize) -> io::Result<()> {
            if let Some(console) = self.console.lock().upgrade() {
                // Draining may block. A late resize can already see the retired handle.
                assert!(console.handle.try_lock().unwrap().is_none());
            }
            self.calls.lock().push(Close(h));
            if h == 17 {
                Err(io::ErrorKind::BrokenPipe.into())
            } else {
                Ok(())
            }
        }
    }
    fn fake(id: isize) -> Arc<Fake> {
        Arc::new(Fake {
            id,
            calls: Mutex::default(),
            console: Mutex::default(),
        })
    }

    #[test]
    fn create_failure_skips_launch_and_close() {
        let os = fake(0);
        let result = Console::start(
            os.clone(),
            Size::cells(0, 777),
            3,
            6,
            2,
            |_| -> io::Result<()> { panic!("launched") },
        );
        assert_eq!(
            result.err().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(*os.calls.lock(), [Create(Size::cells(1, 500), 2)]);
    }

    #[test]
    fn launch_error_survives_cleanup_failure() {
        let os = fake(17);
        let size = Size::cells(84, 31);
        let result = Console::start(os.clone(), size, 3, 6, 0, |h| {
            assert_eq!(h, 17);
            Err::<(), _>(io::ErrorKind::NotFound.into())
        });
        assert_eq!(result.err().unwrap().kind(), io::ErrorKind::NotFound);
        assert_eq!(*os.calls.lock(), [Create(size, 0), Close(17)]);
    }

    #[test]
    fn failed_resize_allows_retry_but_close_is_terminal_even_on_error() {
        for id in [17, 53] {
            let os = fake(id);
            let size = Size::cells(120, 30);
            let (console, child) = Console::start(os.clone(), size, 3, 6, 0, Ok).unwrap();
            let console = Arc::new(console);
            *os.console.lock() = Arc::downgrade(&console);
            assert_eq!(child, id);
            assert_eq!(
                console.resize(Size::cells(0, 900)).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            console.resize(Size::cells(2000, 22)).unwrap();
            assert_eq!(
                console.close().err().map(|e| e.kind()),
                (id == 17).then_some(io::ErrorKind::BrokenPipe)
            );
            console.resize(size).unwrap();
            console.close().unwrap();
            drop(console);
            assert_eq!(
                *os.calls.lock(),
                [
                    Create(size, 0),
                    Resize(id, Size::cells(1, 500)),
                    Resize(id, Size::cells(1000, 22)),
                    Close(id)
                ]
            );
        }
    }
}
