use super::*;

use windows_sys::Win32::Foundation::{ERROR_NO_TOKEN, HANDLE};
use windows_sys::Win32::Security::TOKEN_QUERY;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, OPEN_EXISTING, SECURITY_ANONYMOUS, SECURITY_IDENTIFICATION,
    SECURITY_IMPERSONATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};
use wire::{Call, Chunk, Decoder, Direction, Message, Progress};
use xiu_command::Status;

use super::super::tests::test_dispatcher;

fn connect(name: &str, level: u32) -> io::Result<File> {
    // SAFETY: the name is NUL terminated. The returned client end is owned by File.
    unsafe {
        let handle = CreateFileW(
            wide(name).as_ptr(),
            security::CLIENT_ACCESS,
            0,
            null_mut(),
            OPEN_EXISTING,
            SECURITY_SQOS_PRESENT | level,
            null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(File::from_raw_handle(handle))
    }
}

fn available(handle: HANDLE) -> io::Result<usize> {
    let mut n = 0;
    // SAFETY: asks only for the number of available bytes on this live client handle.
    if unsafe { PeekNamedPipe(handle, null_mut(), 0, null_mut(), &mut n, null_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(n as usize)
}

fn reply(mut client: File) -> Status {
    let mut pid = 0;
    // SAFETY: live client handle and a DWORD out parameter.
    assert_ne!(
        unsafe { GetNamedPipeServerProcessId(client.as_raw_handle(), &mut pid) },
        0
    );
    assert_eq!(pid, std::process::id());
    let frame = Call {
        args: vec!["version".into()],
        tab: None,
        folder: vec![],
        size: None,
    }
    .encode()
    .unwrap();
    client.write_all(&frame).unwrap();

    let mut answer = Decoder::new(Direction::Answer);
    let deadline = Instant::now() + wire::CALL_DEADLINE;
    loop {
        assert!(Instant::now() < deadline, "no End from pipe worker");
        let n = available(client.as_raw_handle()).unwrap();
        if n == 0 {
            thread::park_timeout(Duration::from_millis(2));
            continue;
        }
        let mut buf = vec![0; n];
        client.read_exact(&mut buf).unwrap();
        let mut bytes = buf.as_slice();
        while !bytes.is_empty() {
            match answer.push(bytes) {
                Progress::NeedMore => break,
                Progress::Message {
                    message: Message::Chunk(Chunk::End(status)),
                    ..
                } => {
                    answer.finish().unwrap();
                    return status;
                }
                Progress::Message { consumed, .. } => bytes = &bytes[consumed..],
                other => panic!("unexpected reply {other:?}"),
            }
        }
    }
}

#[test]
fn identification_pipe_round_trip() {
    let name = address().unwrap();
    let mut server = Server::default();
    let pipes = instances(&name).unwrap();
    launch(&mut server, test_dispatcher(), pipes).unwrap();
    assert_eq!(
        reply(connect(&name, SECURITY_IDENTIFICATION).unwrap()),
        Status::Done
    );
}

#[test]
fn the_window_answers_at_the_address_its_tabs_are_told() {
    let mut server = Server::default();
    assert_eq!(server.address(), None);
    start(&mut server, test_dispatcher()).unwrap();
    let client = connect(&server.address().unwrap(), SECURITY_IDENTIFICATION).unwrap();
    assert_eq!(reply(client), Status::Done);
}

#[test]
fn only_identification_and_always_reverted() {
    for level in [
        SECURITY_IDENTIFICATION,
        SECURITY_ANONYMOUS,
        SECURITY_IMPERSONATION,
    ] {
        let name = address().unwrap();
        let mut pipes = instances(&name).unwrap();
        let mut client = connect(&name, level).unwrap();
        client.write_all(b"v").unwrap();
        let pipe = pipes
            .iter_mut()
            .find(|p| available(p.file.as_raw_handle()).ok() == Some(1))
            .unwrap();
        let mut b = [0];
        pipe.read_exact(&mut b).unwrap();
        let caller = pipe.caller();
        if level == SECURITY_IDENTIFICATION {
            let verified = caller.unwrap();
            assert!(verified.account_matches && verified.same_session);
            assert!(verified.integrity_at_least_window);
            assert!(!verified.window_session_is_admin);
        } else {
            assert!(caller.is_err());
        }
        let mut token = null_mut();
        // SAFETY: query the test thread after both successful and failed token acquisition.
        assert_eq!(
            unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) },
            0
        );
        assert_eq!(unsafe { GetLastError() }, ERROR_NO_TOKEN);
    }
}

#[test]
fn four_instances_are_owned_before_serving_and_closed_on_drop() {
    let name = address().unwrap();
    assert!(name.starts_with(&format!(r"\\.\pipe\liminal-xiu-{}-", std::process::id())));
    assert_eq!(name.rsplit('-').next().unwrap().len(), 16);
    assert_ne!(name, address().unwrap());
    let pipes = instances(&name).unwrap();
    assert_eq!(pipes.len(), 4);
    assert_ne!(PIPE_MODE & PIPE_REJECT_REMOTE_CLIENTS, 0);
    assert_ne!(FIRST_INSTANCE & FILE_FLAG_FIRST_PIPE_INSTANCE, 0);
    // This order also exercises the connect-before-accept race. Leave all clients
    // connected without a request while dropping the window handle.
    let clients: Vec<_> = (0..4)
        .map(|_| connect(&name, SECURITY_IDENTIFICATION).unwrap())
        .collect();
    assert!(connect(&name, SECURITY_IDENTIFICATION).is_err());
    let mut server = Server::default();
    launch(&mut server, test_dispatcher(), pipes).unwrap();
    drop(server);
    for client in clients {
        assert!(available(client.as_raw_handle()).is_err());
    }
    assert!(connect(&name, SECURITY_IDENTIFICATION).is_err());
    // A fresh first instance can only be created once the last server handle is gone.
    assert_eq!(instances(&name).unwrap().len(), 4);
}
