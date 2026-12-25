//! Each worker owns one private, non-inheritable pipe for the window's lifetime.
//! All four instances must exist and have their final DACL before starting any worker.
mod security;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_NO_DATA, ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, GetLastError, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, WRITE_DAC,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_NOWAIT,
    PIPE_REJECT_REMOTE_CLIENTS, PeekNamedPipe,
};
use xiu_command::{Caller, wire};

use super::{Connection, Dispatcher, Server, serve};
use security::{Descriptor, Identity};

const INSTANCES: u32 = 4;
const PIPE_MODE: u32 = PIPE_REJECT_REMOTE_CLIENTS | PIPE_NOWAIT;
const FIRST_INSTANCE: u32 = FILE_FLAG_FIRST_PIPE_INSTANCE | WRITE_DAC;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn address() -> io::Result<String> {
    let mut nonce = [0; 8];
    // SAFETY: the system RNG accepts a null algorithm handle and fills these eight bytes.
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            nonce.as_mut_ptr(),
            8,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(io::Error::other("pipe random source unavailable"));
    }
    Ok(format!(
        r"\\.\pipe\liminal-xiu-{}-{:016x}",
        std::process::id(),
        u64::from_le_bytes(nonce)
    ))
}

struct Pipe {
    file: File,
    window: Identity,
    wrote: bool,
}

fn instances(name: &str) -> io::Result<Vec<Pipe>> {
    let window = Identity::window()?;
    let security = Descriptor::bootstrap(&window)?;
    let attributes = security.attributes();
    let name = wide(name);
    let mut pipes = Vec::new();
    for i in 0..INSTANCES {
        let flags = if i == 0 { FIRST_INSTANCE } else { 0 };
        // SAFETY: name and descriptor live for the call. File owns each successful handle.
        let raw = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | flags,
                PIPE_MODE,
                INSTANCES,
                wire::CHUNK_MAX as u32,
                wire::CALL_MAX as u32,
                0,
                &attributes,
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        pipes.push(Pipe {
            file: unsafe { File::from_raw_handle(raw) },
            window: window.clone(),
            wrote: false,
        });
    }
    Descriptor::seal(&window, pipes[0].file.as_raw_handle())?;
    Ok(pipes)
}

pub(super) fn start(server: &mut Server, dispatch: Dispatcher) -> io::Result<()> {
    let address = address()?;
    launch(server, dispatch, instances(&address)?)?;
    server.address = Some(address);
    Ok(())
}

fn launch(server: &mut Server, dispatch: Dispatcher, pipes: Vec<Pipe>) -> io::Result<()> {
    for pipe in pipes {
        let dispatch = dispatch.clone();
        server.spawn(move |stop| pipe.listen(&dispatch, stop))?;
    }
    Ok(())
}

impl Pipe {
    fn listen(mut self, dispatch: &Dispatcher, stop: &AtomicBool) {
        let handle = self.file.as_raw_handle();
        while !stop.load(Ordering::Acquire) {
            // SAFETY: non-overlapped, nonblocking server end exclusively owned by this thread.
            // On a recycled pipe TRUE means listening. Only ERROR_PIPE_CONNECTED means ready.
            if unsafe { ConnectNamedPipe(handle, null_mut()) } != 0 {
                continue;
            }
            match unsafe { GetLastError() } {
                ERROR_PIPE_LISTENING => {
                    thread::park_timeout(Duration::from_millis(40));
                    continue;
                }
                ERROR_PIPE_CONNECTED => {
                    self.wrote = false;
                    serve(&mut self, dispatch, stop);
                    // DisconnectNamedPipe discards unread bytes. Let the client consume End
                    // and close. FlushFileBuffers could block shutdown forever on a stalled reader.
                    let sent = Instant::now();
                    while self.wrote
                        && !stop.load(Ordering::Acquire)
                        && sent.elapsed() < wire::CALL_DEADLINE
                        && !self.disconnected()
                    {
                        thread::park_timeout(Duration::from_millis(10));
                    }
                }
                ERROR_NO_DATA => {} // client closed between connect and accept
                _ => return,
            }
            // SAFETY: the worker still owns the same server end.
            if unsafe { DisconnectNamedPipe(handle) } == 0 {
                return;
            }
        }
    }
}

impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.file.read(buf) {
            Err(e) if e.raw_os_error() == Some(ERROR_NO_DATA as i32) => {
                Err(io::ErrorKind::WouldBlock.into())
            }
            // A PIPE_NOWAIT read can also succeed with no bytes while the client is still
            // connected and has not written yet. Only a gone client is end of file.
            Ok(0) if !buf.is_empty() && !self.disconnected() => {
                Err(io::ErrorKind::WouldBlock.into())
            }
            result => result,
        }
    }
}

impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self.file.write(buf)? {
            0 if !buf.is_empty() => Err(io::ErrorKind::WouldBlock.into()),
            n => {
                self.wrote |= n > 0;
                Ok(n)
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(()) // no userspace buffer
    }
}

impl Connection for Pipe {
    fn caller(&self) -> io::Result<Caller> {
        self.window.caller(self.file.as_raw_handle())
    }

    fn disconnected(&self) -> bool {
        // SAFETY: no bytes are copied and the handle is private to this thread.
        unsafe {
            PeekNamedPipe(
                self.file.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                null_mut(),
            ) == 0
        }
    }
}
