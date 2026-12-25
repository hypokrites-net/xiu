use super::super::tests::test_dispatcher;
use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};
use xiu_command::Status;
use xiu_command::wire::{CALL_DEADLINE, Call, Chunk, Decoder, Direction, Message, Progress};

fn scratch() -> PathBuf {
    let path = std::env::temp_dir().join(format!("xiu-r6-{:016x}", nonce().unwrap()));
    DirBuilder::new().mode(0o700).create(&path).unwrap();
    path
}

#[test]
fn refuses_relative_insecure_or_symlinked_runtime_paths() {
    assert!(Endpoint::bind(None).is_err());
    assert!(Endpoint::bind(Some(Path::new("."))).is_err());
    let runtime = scratch();
    let child = runtime.join("liminal-xiu");
    symlink(&runtime, &child).unwrap();
    assert!(Endpoint::bind(Some(&runtime)).is_err());
    assert!(Endpoint::bind(Some(&child)).is_err());
    fs::remove_file(&child).unwrap();
    fs::create_dir(&child).unwrap();
    fs::set_permissions(&child, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Endpoint::bind(Some(&runtime)).is_err());
    fs::remove_dir(&child).unwrap();
    fs::remove_dir(&runtime).unwrap();
}

#[test]
fn another_user_is_refused_even_in_the_same_session() {
    use xiu_command::{Rating, check};
    for rating in [Rating::Query, Rating::Act, Rating::Log] {
        assert!(!check(rating, caller(1000, 1001, true)));
    }
    assert!(check(Rating::Query, caller(1000, 1000, false)));
    assert!(!check(Rating::Act, caller(1000, 1000, false)));
    assert!(check(Rating::Act, caller(1000, 1000, true)));
    assert!(!check(Rating::Log, caller(1000, 1000, true)));
}

#[test]
fn the_window_answers_at_the_address_its_tabs_are_told() {
    let runtime = scratch();
    let mut server = Server::default();
    assert_eq!(server.address(), None);
    // `xiu` takes the address only below its own XDG_RUNTIME_DIR, whose last slashes it leaves out
    let spelled = PathBuf::from(format!("{}//", runtime.display()));
    start_in(&mut server, test_dispatcher(), Some(&spelled)).unwrap();
    let address = server.address().unwrap();
    let child = runtime.join("liminal-xiu");
    assert!(address.starts_with(&format!("{}/", child.display())));
    UnixStream::connect(&address).unwrap();
    drop(server);
    fs::remove_dir(&child).unwrap();
    fs::remove_dir(&runtime).unwrap();
}

/// Sends one call and reads its whole answer.
fn ask(client: &mut UnixStream, args: &[&str]) -> Status {
    let call = Call {
        args: args.iter().map(|s| (*s).to_owned()).collect(),
        tab: None,
        folder: vec![],
        size: None,
    };
    client.write_all(&call.encode().unwrap()).unwrap();
    let mut answer = Vec::new();
    client.read_to_end(&mut answer).unwrap();
    let mut decoder = Decoder::new(Direction::Answer);
    let (mut bytes, mut end) = (answer.as_slice(), None);
    while !bytes.is_empty() {
        let Progress::Message {
            message: Message::Chunk(chunk),
            consumed,
        } = decoder.push(bytes)
        else {
            panic!("malformed reply")
        };
        bytes = &bytes[consumed..];
        if let Chunk::End(status) = chunk {
            assert!(bytes.is_empty());
            end = Some(status);
        }
    }
    decoder.finish().unwrap();
    end.unwrap()
}

#[test]
fn unix_round_trip_checks_peercred_and_drop_removes_socket() {
    let runtime = scratch();
    let endpoint = Endpoint::bind(Some(&runtime)).unwrap();
    let child = runtime.join("liminal-xiu");
    let directory = private_dir(&child).unwrap();
    let entries: Vec<_> = fs::read_dir(&child).unwrap().collect();
    assert_eq!(entries.len(), 1);
    let name = entries[0].as_ref().unwrap().file_name();
    assert_eq!(Some(name.as_os_str()), endpoint.socket.file_name());
    let mut server = Server::default();
    launch(&mut server, test_dispatcher(), endpoint).unwrap();
    // The window decides by its rule. Where the tests run, that is a login or it is none.
    let own = std::process::id();
    let act = if session::same_session(uid(), own, own, session::proc_file) {
        Status::Done
    } else {
        Status::Refused
    };
    for (args, expected) in [(&["version"][..], Status::Done), (&["title", "a"], act)] {
        let mut client = UnixStream::connect(under(&directory).join(&name)).unwrap();
        client.set_read_timeout(Some(CALL_DEADLINE)).unwrap();
        let peer = credentials(&client).unwrap();
        assert_eq!(peer.uid, uid());
        assert_eq!(peer.pid as u32, own);
        assert_eq!(ask(&mut client, args), expected);
    }
    drop(server);
    assert!(!child.join(name).try_exists().unwrap());
    fs::remove_dir(&child).unwrap();
    fs::remove_dir(&runtime).unwrap();
}
