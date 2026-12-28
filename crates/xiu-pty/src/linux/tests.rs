use super::*;
use std::collections::VecDeque;

#[derive(Default)]
struct State {
    calls: Vec<String>,
    next: u32,
    fail_dup: bool,
    awake: bool,
    interrupt_wake: bool,
    foreground: i32,
    polls: VecDeque<io::Result<(bool, bool)>>,
    reads: VecDeque<io::Result<Vec<u8>>>,
    observations: VecDeque<io::Result<()>>,
    statuses: VecDeque<io::Result<i32>>,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<State>>);
struct Fd(u32, Fake);
impl Drop for Fd {
    fn drop(&mut self) {
        self.1.log(format!("close {}", self.0));
    }
}
impl Fake {
    fn log(&self, msg: String) {
        self.0.lock().calls.push(msg)
    }
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().calls)
    }
    fn fd(&self) -> Fd {
        let mut s = self.0.lock();
        s.next += 1;
        Fd(s.next, self.clone())
    }
    fn start(&self, pid: u32) -> Spawned {
        start_session(self.clone(), &pid, Size::cells(2048, 0)).unwrap()
    }
}
impl Sys for Fake {
    type Fd = Fd;
    type Start = u32;
    fn leader(&self) -> io::Result<Fd> {
        self.log("open".into());
        Ok(self.fd())
    }
    fn grant(&self, fd: &Fd) -> io::Result<()> {
        self.log(format!("grant {}", fd.0));
        Ok(())
    }
    fn unlock(&self, fd: &Fd) -> io::Result<()> {
        self.log(format!("unlock {}", fd.0));
        Ok(())
    }
    fn follower(&self, fd: &Fd) -> io::Result<Fd> {
        self.log(format!("follower {}", fd.0));
        Ok(self.fd())
    }
    fn utf8(&self, fd: &Fd) -> io::Result<()> {
        self.log(format!("utf8 {}", fd.0));
        Ok(())
    }
    fn resize(&self, fd: &Fd, s: Size) -> io::Result<()> {
        self.log(format!(
            "size {} {} {} {} {}",
            fd.0, s.cols, s.rows, s.px_width, s.px_height
        ));
        Ok(())
    }
    fn nonblocking(&self, fd: &Fd) -> io::Result<()> {
        self.log(format!("nonblock {}", fd.0));
        Ok(())
    }
    fn event(&self) -> io::Result<Fd> {
        self.log("event".into());
        Ok(self.fd())
    }
    fn dup(&self, fd: &Fd) -> io::Result<Fd> {
        self.log(format!("dup {}", fd.0));
        if fd.0 == 1 && self.0.lock().fail_dup {
            return Err(ErrorKind::Other.into());
        }
        Ok(self.fd())
    }
    fn launch(&self, pid: &u32, stdio: [Fd; 3]) -> io::Result<(u32, Option<Data>)> {
        self.log(format!(
            "launch {pid} {:?}",
            stdio.each_ref().map(|fd| fd.0)
        ));
        Ok((*pid, None))
    }
    fn poll(&self, fd: &Fd, writing: bool, wake: &Fd) -> io::Result<(bool, bool)> {
        self.log(format!("poll {} {writing} {}", fd.0, wake.0));
        let mut s = self.0.lock();
        s.polls.pop_front().unwrap_or(Ok((true, s.awake)))
    }
    fn read(&self, fd: &Fd, buf: &mut [u8]) -> io::Result<usize> {
        self.log(format!("read {}", fd.0));
        let data = self.0.lock().reads.pop_front().unwrap()?;
        buf[..data.len()].copy_from_slice(&data);
        Ok(data.len())
    }
    fn write(&self, fd: &Fd, buf: &[u8]) -> io::Result<usize> {
        self.log(format!("write {}", fd.0));
        if fd.0 == 3 {
            assert_eq!(buf, 1u64.to_ne_bytes());
            if std::mem::take(&mut self.0.lock().interrupt_wake) {
                return Err(ErrorKind::Interrupted.into());
            }
            self.0.lock().awake = true;
            Ok(buf.len())
        } else {
            Err(ErrorKind::WouldBlock.into())
        }
    }
    fn foreground(&self, fd: &Fd) -> Option<i32> {
        self.log(format!("foreground {}", fd.0));
        Some(self.0.lock().foreground)
    }
    fn processes(&self, pid: u32) -> Option<Vec<Proc>> {
        self.log(format!("session {pid}"));
        Some(
            [pid, pid + 7]
                .map(|pid| Proc {
                    pid,
                    name: String::new(),
                    idle_helper: false,
                })
                .into(),
        )
    }
    fn kill(&self, pid: u32) {
        self.log(format!("kill {pid}"))
    }
    fn observe(&self, pid: u32) -> io::Result<()> {
        self.log(format!("observe {pid}"));
        self.0.lock().observations.pop_front().unwrap()
    }
    fn reap(&self, pid: u32) -> io::Result<i32> {
        self.log(format!("reap {pid}"));
        self.0.lock().statuses.pop_front().unwrap()
    }
}

#[test]
fn follower_goes_to_stdio_and_each_leader_owner_closes_its_own_fd() {
    let f = Fake::default();
    let Spawned {
        mut reader,
        mut writer,
        pty,
        ..
    } = f.start(42);
    assert_eq!(
        f.take(),
        [
            "open",
            "grant 1",
            "unlock 1",
            "follower 1",
            "utf8 2",
            "size 1 1000 1 0 0",
            "nonblock 1",
            "event",
            "dup 1",
            "dup 1",
            "dup 2",
            "dup 2",
            "launch 42 [6, 7, 2]",
            "close 6",
            "close 7",
            "close 2"
        ]
    );
    assert!(!pty.close_gated());
    assert_eq!(pty.pid(), 42);
    for group in [51, 73] {
        f.0.lock().foreground = group;
        assert_eq!(pty.running().unwrap().last().unwrap().pid, group as u32);
        pty.resize(Size {
            cols: group as u16,
            rows: 999,
            px_width: 812,
            px_height: 317,
        })
        .unwrap();
        assert_eq!(
            f.take(),
            [
                "session 42",
                "foreground 5",
                &format!("size 5 {group} 500 812 317")
            ]
        );
    }
    f.0.lock().interrupt_wake = true;
    pty.close();
    assert!(f.0.lock().awake);
    pty.resize(Size::cells(10, 20)).unwrap();
    drop(pty);
    assert_eq!(f.take(), ["close 5", "write 3", "write 3"]);
    assert_eq!(reader.read(&mut [0]).unwrap(), 0);
    assert_eq!(
        writer.write(b"x").unwrap_err().kind(),
        ErrorKind::BrokenPipe
    );
    drop(reader);
    drop(writer);
    assert_eq!(
        f.take(),
        [
            "poll 1 false 3",
            "close 1",
            "write 4",
            "poll 4 true 3",
            "close 4",
            "close 3"
        ]
    );
}

#[test]
fn setup_failure_never_leaves_a_child_without_a_waiter() {
    let f = Fake::default();
    f.0.lock().fail_dup = true;
    assert!(start_session(f.clone(), &37, Size::cells(80, 24)).is_err());
    let calls = f.take();
    assert!(!calls.iter().any(|c| c.starts_with("launch")));
    for fd in 1..=3 {
        assert!(calls.contains(&format!("close {fd}")));
    }
}

#[test]
fn interrupted_reads_drain_before_eio_or_eof_and_empty_reads_leave_the_leader_open() {
    for (data, end) in [
        (b"bye".to_vec(), Err(io::Error::from_raw_os_error(5))),
        (b"last bytes".to_vec(), Ok(vec![])),
    ] {
        let f = Fake::default();
        let mut child = f.start(61);
        f.take();
        f.0.lock()
            .polls
            .push_back(Err(ErrorKind::Interrupted.into()));
        f.0.lock().reads = [
            Err(ErrorKind::Interrupted.into()),
            Err(ErrorKind::WouldBlock.into()),
            Ok(data.clone()),
            end,
        ]
        .into();
        assert_eq!(child.reader.read(&mut []).unwrap(), 0);
        assert!(f.take().is_empty());
        let mut out = vec![];
        child.reader.read_to_end(&mut out).unwrap();
        assert_eq!(out, data);
        assert_eq!(child.reader.read(&mut [0]).unwrap(), 0);
        assert_eq!(
            f.take(),
            [
                "poll 1 false 3",
                "poll 1 false 3",
                "read 1",
                "poll 1 false 3",
                "read 1",
                "poll 1 false 3",
                "read 1",
                "poll 1 false 3",
                "read 1",
                "close 1"
            ]
        );
    }
}

#[test]
fn forced_signals_stop_at_reap_and_both_waits_retry_interruptions() {
    for (pid, status, end) in [(23, 19 << 8, Ended::Exit(19)), (81, 15, Ended::Signal(15))] {
        let f = Fake::default();
        let child = f.start(pid);
        f.take();
        f.0.lock().observations = [Err(ErrorKind::Interrupted.into()), Ok(())].into();
        f.0.lock().statuses = [Err(ErrorKind::Interrupted.into()), Ok(status)].into();
        child.pty.end_forcibly().unwrap();
        assert_eq!(child.pty.wait(), end);
        child.pty.end_forcibly().unwrap();
        assert_eq!(
            f.take(),
            [
                format!("session {pid}"),
                format!("kill {pid}"),
                format!("kill {}", pid + 7),
                format!("observe {pid}"),
                format!("observe {pid}"),
                format!("reap {pid}"),
                format!("reap {pid}")
            ]
        );
    }
}

#[test]
fn lost_child_identity_prevents_signalling_and_drop_closes_before_wake() {
    let f = Fake::default();
    let child = f.start(97);
    f.take();
    f.0.lock()
        .observations
        .push_back(Err(io::Error::from_raw_os_error(10)));
    assert_eq!(child.pty.wait(), Ended::Unknown);
    child.pty.end_forcibly().unwrap();
    drop(child.pty);
    assert_eq!(f.take(), ["observe 97", "close 5", "write 3"]);
}
