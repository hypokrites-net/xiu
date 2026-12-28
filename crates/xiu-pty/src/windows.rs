//! ConPTY, in its order:
//!
//! 1. the program's full path ([`crate::resolve`], with [`SystemProbe`]);
//! 2. two synchronous pipes (`CreatePipe`), the console's input and output;
//! 3. `CreatePseudoConsole` with the size clamped and no flags;
//! 4. Xiu's copies of the console's own ends closed; the input's write end kept open for the whole session;
//! 5. an attribute list with `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE`;
//! 6. `STARTUPINFOEXW` with `STARTF_USESTDHANDLES` and no standard handles, so none of Xiu's own reaches the shell. A
//!    program whose data has pipes of its own ([`Start::pipes`]) gets those, named in
//!    `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, and inherits nothing else;
//! 7. `CreateProcessW` with no other handles inherited, suspended, with the environment block, and never
//!    `CREATE_NO_WINDOW`, `DETACHED_PROCESS` or `CREATE_NEW_CONSOLE`;
//! 8. a job object per tab (`BREAKAWAY_OK`, never `KILL_ON_JOB_CLOSE`), the child put in it while suspended, then
//!    resumed;
//! 9. `ResizePseudoConsole` for sizes, `ClosePseudoConsole` by the session's closer thread.
//!
//! The ConPTY is Windows' own (inbox conhost).

use std::ffi::c_void;
#[cfg(not(test))]
use std::fs::File;
use std::io;
#[cfg(not(test))]
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(not(test))]
use std::sync::Weak;

use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, PROCESSINFOCLASS};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_MORE_DATA, FALSE, GetLastError, HANDLE, INVALID_HANDLE_VALUE, UNICODE_STRING,
};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject,
};
use windows_sys::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, SetDefaultDllDirectories,
};
#[cfg(not(test))]
use windows_sys::Win32::System::Pipes::{CreatePipe, PIPE_NOWAIT, SetNamedPipeHandleState};
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, OpenProcess, PROCESS_CREATION_FLAGS,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
#[cfg(not(test))]
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess, INFINITE,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
    ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject,
};

use crate::Size;
use crate::env::Wide;
use crate::running::{Proc, idle_helper_line, is_idle_helper};
#[cfg(not(test))]
use crate::{Ended, Pty, Spawned};
#[cfg(not(test))]
use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle};
#[cfg(not(test))]
use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, TerminateJobObject};

/// The flags a tab's process is created with: extended start-up information (for the attribute
/// list), a UTF-16 environment block, and suspended until it is in the tab's job.
pub const CREATION_FLAGS: PROCESS_CREATION_FLAGS =
    EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED;

/// The job's only limit flag: programs that ask to leave the job still can. Never
/// `KILL_ON_JOB_CLOSE`, so Xiu ending never kills a tab's programs.
pub const JOB_LIMITS: u32 = JOB_OBJECT_LIMIT_BREAKAWAY_OK;

/// The flags a tab's process is created with, given the limits of the job Xiu itself runs in, if any: when that
/// job allows it, the child breaks away from it ([`CREATE_BREAKAWAY_FROM_JOB`]), so a launcher's job with
/// `KILL_ON_JOB_CLOSE` does not end the tab's programs with Xiu; it is then put in the tab's own job as always.
/// A job that does not allow breaking away would refuse the start, so the flag is never asked of one.
pub fn creation_flags(parent_job_limits: Option<u32>) -> PROCESS_CREATION_FLAGS {
    match parent_job_limits {
        Some(limits) if limits & JOB_OBJECT_LIMIT_BREAKAWAY_OK != 0 => {
            CREATION_FLAGS | CREATE_BREAKAWAY_FROM_JOB
        }
        _ => CREATION_FLAGS,
    }
}

/// The limit flags of the job this process runs in, or `None` when it runs in none (or they cannot be read).
fn own_job_limits() -> Option<u32> {
    let mut in_job = 0;
    // SAFETY: this process's own pseudo-handle; a null job asks about any job.
    if unsafe { IsProcessInJob(GetCurrentProcess(), std::ptr::null_mut(), &mut in_job) } == 0
        || in_job == 0
    {
        return None;
    }
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a null job is the caller's own; `info` is the structure the class names, its size given.
    let ok = unsafe {
        QueryInformationJobObject(
            std::ptr::null_mut(),
            JobObjectExtendedLimitInformation,
            &mut info as *mut _ as *mut c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(info.BasicLimitInformation.LimitFlags)
}

/// `CreatePseudoConsole`'s flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flags(u32);

impl Flags {
    /// A tab's: none, so never `PSEUDOCONSOLE_INHERIT_CURSOR`, win32-input-mode or passthrough.
    pub const fn tab() -> Flags {
        Flags(0)
    }

    pub fn raw(self) -> u32 {
        self.0
    }
}

type CreateFn = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> i32;
type ResizeFn = unsafe extern "system" fn(HPCON, COORD) -> i32;
type CloseFn = unsafe extern "system" fn(HPCON);

/// What makes the pseudoconsoles: Windows' own ConPTY.
pub struct Api {
    create: CreateFn,
    resize: ResizeFn,
    close: CloseFn,
}

impl Api {
    /// Windows' own (kernel32's, served by the inbox conhost).
    pub fn inbox() -> Arc<Api> {
        Arc::new(Api {
            create: CreatePseudoConsole,
            resize: ResizePseudoConsole,
            close: ClosePseudoConsole,
        })
    }
}

/// What to start in a new pseudoconsole.
pub struct Start {
    /// The program's full path (resolved).
    pub program: String,
    pub args: Vec<String>,
    /// The command line in place of the usual one for `program` and `args` ([`crate::cmdline::Line`]).
    pub line: Option<String>,
    /// The start folder; Xiu's own when `None`.
    pub cwd: Option<PathBuf>,
    /// The environment block ([`crate::env::windows_block`]).
    pub env: Vec<u16>,
    pub size: Size,
    pub flags: Flags,
    /// Its input and output are pipes ([`crate::Spawned::take_data`]). It still has the console, where it asks, and
    /// its errors go where the console's output goes.
    pub pipes: bool,
}

/// A handle closed when dropped.
struct Owned(HANDLE);

// SAFETY: a kernel handle may be used and closed from any thread.
unsafe impl Send for Owned {}
unsafe impl Sync for Owned {}

#[cfg(not(test))]
impl Owned {
    fn take(&mut self) -> HANDLE {
        std::mem::replace(&mut self.0, std::ptr::null_mut())
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: the handle is ours and closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}

#[cfg(not(test))]
struct Native(Arc<Api>);

#[cfg(not(test))]
impl crate::console::ConsoleOs for Native {
    type End = Owned;
    fn create(&self, size: Size, input: &Owned, output: &Owned, flags: u32) -> io::Result<HPCON> {
        let mut handle = 0;
        // SAFETY: both pipe ends stay live through the call.
        let hr = unsafe { (self.0.create)(coord(size), input.0, output.0, flags, &mut handle) };
        check("CreatePseudoConsole", hr)?;
        Ok(handle)
    }
    fn resize(&self, h: HPCON, size: Size) -> io::Result<()> {
        // SAFETY: Console holds the handle lock throughout this call.
        check("ResizePseudoConsole", unsafe {
            (self.0.resize)(h, coord(size))
        })
    }
    fn close(&self, h: HPCON) -> io::Result<()> {
        // SAFETY: Console took the handle once after the last resize.
        // Native close returns void. The session watches for a surviving child.
        unsafe { (self.0.close)(h) };
        Ok(())
    }
}

#[cfg(not(test))]
fn coord(size: Size) -> COORD {
    COORD {
        X: size.cols as i16,
        Y: size.rows as i16,
    }
}

#[cfg(not(test))]
fn check(op: &str, hr: i32) -> io::Result<()> {
    if hr < 0 {
        Err(io::Error::other(format!(
            "{op} failed: 0x{:08X}",
            hr as u32
        )))
    } else {
        Ok(())
    }
}

#[cfg(not(test))]
pub struct Conpty {
    console: crate::console::Console<Native>,
    process: Owned,
    job: Option<Owned>,
    pid: u32,
    input: Weak<File>,
}

/// Starts `start` in a new pseudoconsole made by `api`.
#[cfg(not(test))]
pub fn spawn(api: &Arc<Api>, start: &Start) -> io::Result<Spawned> {
    let (in_read, mut in_write) = pipe()?;
    let (mut out_read, out_write) = pipe()?;
    let (its, data) = if start.pipes {
        let (its_input, to) = io::pipe()?;
        let (from, its_output) = io::pipe()?;
        let its = [
            inheritable(its_input.as_raw_handle())?,
            inheritable(its_output.as_raw_handle())?,
            inheritable(out_write.0)?,
        ];
        let data: crate::Data = (Box::new(from), Box::new(to));
        (Some(its), Some(data))
    } else {
        (None, None)
    };
    let (console, (process, pid, job, reader, writer)) = crate::console::Console::start(
        Arc::new(Native(api.clone())),
        start.size,
        in_read,
        out_write,
        start.flags.raw(),
        move |hpc| {
            let flags = creation_flags(own_job_limits());
            let (process, pid, job) = start_process(hpc, start, flags, its.as_ref())?;
            // The child has its own now. With Xiu's copies open a pipe would never end.
            drop(its);
            // SAFETY: each handle is ours alone, moved into the File that closes it.
            let reader = unsafe { File::from_raw_handle(out_read.take()) };
            let writer = unsafe { File::from_raw_handle(in_write.take()) };
            Ok((process, pid, job, reader, writer))
        },
    )?;
    let writer = Arc::new(writer);
    let input = Arc::downgrade(&writer);
    Ok(Spawned::new(
        Box::new(reader),
        Box::new(InputPipe(writer)),
        Arc::new(Conpty {
            console,
            process,
            job,
            pid,
            input,
        }),
    )
    .with_data(data))
}

/// A copy of `handle` that a child can be given.
#[cfg(not(test))]
fn inheritable(handle: HANDLE) -> io::Result<Owned> {
    let mut copy: HANDLE = std::ptr::null_mut();
    // SAFETY: both processes are this one, and the caller holds `handle` open through the call.
    let ok = unsafe {
        let own = GetCurrentProcess();
        DuplicateHandle(own, handle, own, &mut copy, 0, 1, DUPLICATE_SAME_ACCESS)
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Owned(copy))
}

#[cfg(not(test))]
struct InputPipe(Arc<File>);

#[cfg(not(test))]
impl io::Write for InputPipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match (&*self.0).write(bytes) {
            // A nonblocking byte pipe reports a full buffer as a successful zero-byte write.
            Ok(0) if !bytes.is_empty() => Err(io::ErrorKind::WouldBlock.into()),
            result => result,
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        // Writes already go to the pipe. Flushing a Windows pipe can wait for its reader.
        Ok(())
    }
}

#[cfg(not(test))]
fn start_process(
    hpc: HPCON,
    start: &Start,
    flags: PROCESS_CREATION_FLAGS,
    its: Option<&[Owned; 3]>,
) -> io::Result<(Owned, u32, Option<Owned>)> {
    // The only handles that the child inherits. The list reads them until the process is made.
    let given = its.map(|its| its.each_ref().map(|end| end.0));
    let attributes = 1 + u32::from(given.is_some());
    // step 5: the attribute list
    let mut bytes: usize = 0;
    // SAFETY: the first call only asks for the size.
    unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), attributes, 0, &mut bytes) };
    let mut list = vec![0u64; bytes.div_ceil(8)];
    let attrs = list.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
    // SAFETY: `list` holds `bytes` bytes, 8-aligned.
    if unsafe { InitializeProcThreadAttributeList(attrs, attributes, 0, &mut bytes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let result = (|| {
        // SAFETY: the value is the pseudoconsole's handle itself, as the attribute asks.
        let ok = unsafe {
            UpdateProcThreadAttribute(
                attrs,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                hpc as *const c_void,
                std::mem::size_of::<HPCON>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // step 6: no standard handles, or the pipes and no other handle
        let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        if let Some(given) = &given {
            // SAFETY: `given` lives until after CreateProcessW, and holds as many handles as is said.
            let ok = unsafe {
                UpdateProcThreadAttribute(
                    attrs,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    given.as_ptr().cast(),
                    std::mem::size_of_val(given),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            [
                si.StartupInfo.hStdInput,
                si.StartupInfo.hStdOutput,
                si.StartupInfo.hStdError,
            ] = *given;
        }
        si.lpAttributeList = attrs;
        // step 7
        let app = wide(start.program.as_ref());
        let line = match &start.line {
            Some(line) => line.clone(),
            None => crate::cmdline::command_line(&start.program, &start.args),
        };
        let mut line = wide(line.as_ref());
        let cwd = start.cwd.as_ref().map(|c| wide(c.as_os_str()));
        let mut env = start.env.clone();
        if env.len() < 2 || env[env.len() - 2..] != [0, 0] {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the environment block is not ended",
            ));
        }
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: every pointer is valid for the call; the command line is writable as CreateProcessW asks.
        let ok = unsafe {
            CreateProcessW(
                app.as_ptr(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                i32::from(given.is_some()),
                flags,
                env.as_mut_ptr() as *const c_void,
                cwd.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
                &si.StartupInfo,
                &mut pi,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let process = Owned(pi.hProcess);
        let thread = Owned(pi.hThread);
        // step 8: the job, while suspended
        let job = match tab_job() {
            Ok(job) => {
                // SAFETY: both handles are valid.
                if unsafe { AssignProcessToJobObject(job.0, process.0) } == 0 {
                    log::warn!(
                        "the tab's job could not take its shell: {}",
                        io::Error::last_os_error()
                    );
                    None
                } else {
                    Some(job)
                }
            }
            Err(e) => {
                log::warn!("the tab's job could not be made: {e}");
                None
            }
        };
        // SAFETY: the thread's handle is valid; it was created suspended.
        if unsafe { ResumeThread(thread.0) } == u32::MAX {
            let e = io::Error::last_os_error();
            // the child never ran an instruction of its own: ended here, so no suspended process is left behind in
            // a job that never ends it
            // SAFETY: the process's handle is valid.
            unsafe { TerminateProcess(process.0, 1) };
            return Err(e);
        }
        Ok((process, pi.dwProcessId, job))
    })();
    // SAFETY: initialized above, deleted once.
    unsafe { DeleteProcThreadAttributeList(attrs) };
    result
}

fn tab_job() -> io::Result<Owned> {
    // SAFETY: an unnamed job with default security.
    let job = Owned(unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) });
    if job.0.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    info.BasicLimitInformation.LimitFlags = JOB_LIMITS;
    // SAFETY: `info` is the structure the class names, its size given.
    let ok = unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

#[cfg(not(test))]
fn pipe() -> io::Result<(Owned, Owned)> {
    let mut read: HANDLE = std::ptr::null_mut();
    let mut write: HANDLE = std::ptr::null_mut();
    // SAFETY: synchronous, not inheritable (no security attributes), the default size.
    if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((Owned(read), Owned(write)))
}

#[cfg(not(test))]
impl Pty for Conpty {
    fn close_on_exit(&self) -> bool {
        true
    }

    fn prepare_session_input(&self) -> io::Result<()> {
        if let Some(input) = self.input.upgrade() {
            // Raw callers keep a blocking writer. Only Session retries a full pipe.
            // SAFETY: the upgraded File keeps the write handle live for the call.
            let ok = unsafe {
                SetNamedPipeHandleState(
                    input.as_raw_handle(),
                    &PIPE_NOWAIT,
                    std::ptr::null(),
                    std::ptr::null(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn pid(&self) -> u32 {
        self.pid
    }

    fn resize(&self, size: Size) -> io::Result<()> {
        self.console.resize(size)
    }

    fn wait(&self) -> Ended {
        // SAFETY: the process handle stays open for this value's life.
        unsafe { WaitForSingleObject(self.process.0, INFINITE) };
        let mut code = 0u32;
        // SAFETY: as above.
        if unsafe { GetExitCodeProcess(self.process.0, &mut code) } == 0 {
            return Ended::Unknown;
        }
        Ended::from_windows(code)
    }

    fn close(&self) {
        if let Err(e) = self.console.close() {
            log::warn!("term.close: pid {}: {e}", self.pid);
        }
    }

    fn running(&self) -> Option<Vec<Proc>> {
        running_in(self.job.as_ref())
    }

    fn end_forcibly(&self) -> io::Result<()> {
        let Some(job) = &self.job else {
            return Err(io::Error::other("the tab has no job"));
        };
        // SAFETY: the job's handle is valid.
        if unsafe { TerminateJobObject(job.0, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// What still runs in a tab with this job: `None` when there is no job (the child could not be put in one) or it
/// cannot be read, so the tab is unknown rather than idle.
fn running_in(job: Option<&Owned>) -> Option<Vec<Proc>> {
    job_processes(job?.0, 64)
}

/// The processes in `job`, by name (of their arguments only what [`Proc::idle_helper`] says): the list read with
/// room for `room` ids first, and again with more room while Windows says there is more (`ERROR_MORE_DATA`).
fn job_processes(job: HANDLE, mut room: usize) -> Option<Vec<Proc>> {
    const MOST: usize = 1 << 16;
    loop {
        let words = 2 + room; // two u32 counts (one usize together on 64-bit), then the ids
        let mut buf = vec![0usize; words];
        // SAFETY: the buffer holds the header and `room` ids, its size given.
        let ok = unsafe {
            QueryInformationJobObject(
                job,
                JobObjectBasicProcessIdList,
                buf.as_mut_ptr() as *mut c_void,
                (buf.len() * std::mem::size_of::<usize>()) as u32,
                std::ptr::null_mut(),
            )
        };
        let base = buf.as_ptr() as *const u8;
        // SAFETY: the buffer starts with the structure Windows filled (its counts also when there is more data).
        let list = unsafe { &*(base as *const JOBOBJECT_BASIC_PROCESS_ID_LIST) };
        if ok == 0 {
            // SAFETY: read right after the failed call.
            let more = unsafe { GetLastError() } == ERROR_MORE_DATA;
            if more && room < MOST {
                room = (list.NumberOfAssignedProcesses as usize + 16)
                    .max(room * 2)
                    .min(MOST);
                continue;
            }
            return None;
        }
        let n = (list.NumberOfProcessIdsInList as usize).min(room);
        let at = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList);
        // SAFETY: the ids run on past the one the type declares, inside the buffer: read through its own pointer.
        let ids = unsafe { base.add(at) as *const usize };
        return Some(
            (0..n)
                .map(|i| {
                    // SAFETY: `n` ids follow the header inside the buffer.
                    process(unsafe { *ids.add(i) } as u32)
                })
                .collect(),
        );
    }
}

/// The process as a tab lists it. One that cannot be opened has no name, and counts.
fn process(pid: u32) -> Proc {
    let opened = open_process(pid);
    let name = opened.as_ref().and_then(name_of).unwrap_or_default();
    let started_so = || idle_helper_of(opened.as_ref()?);
    let idle_helper = is_idle_helper(&name, started_so);
    Proc {
        pid,
        name,
        idle_helper,
    }
}

/// Opened with the least access there is.
fn open_process(pid: u32) -> Option<Owned> {
    // SAFETY: the handle is checked and closed by Owned.
    let h = Owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid) });
    (!h.0.is_null()).then_some(h)
}

/// Whether the process was started as an idle helper of zeta. Its command line does not leave this function.
fn idle_helper_of(h: &Owned) -> Option<bool> {
    /// `ProcessCommandLineInformation`: a `UNICODE_STRING` and behind it its text (Windows 8.1 and later).
    const COMMAND_LINE: PROCESSINFOCLASS = 60;
    // The longest text that the structure can tell of (its length is a u16 of bytes), and the structure.
    let mut buf = vec![0u64; ((1 << 16) + std::mem::size_of::<UNICODE_STRING>()) / 8 + 1];
    let mut filled = 0;
    // SAFETY: `buf` is aligned for the structure and as long as is said.
    let status = unsafe {
        NtQueryInformationProcess(
            h.0,
            COMMAND_LINE,
            buf.as_mut_ptr().cast(),
            std::mem::size_of_val(&buf[..]) as u32,
            &mut filled,
        )
    };
    if status < 0 {
        return None;
    }
    // SAFETY: the call filled the structure, which is plain data.
    let text = unsafe { &*buf.as_ptr().cast::<UNICODE_STRING>() };
    let units = usize::from(text.Length) / 2;
    let from = (text.Buffer as usize).checked_sub(buf.as_ptr() as usize)?;
    if from % 2 != 0 || from + units * 2 > std::mem::size_of_val(&buf[..]) {
        return None;
    }
    // SAFETY: the text lies inside `buf`, as was just looked at, and is read through the pointer of `buf`.
    let line = unsafe {
        let start = buf.as_ptr().cast::<u8>().add(from).cast::<u16>();
        std::slice::from_raw_parts(start, units)
    };
    Some(idle_helper_line(&String::from_utf16(line).ok()?))
}

/// A process's executable's file name, read with the least access there is.
pub fn process_name(pid: u32) -> Option<String> {
    name_of(&open_process(pid)?)
}

fn name_of(h: &Owned) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` units.
    if unsafe { QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) }
        == 0
    {
        return None;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    Some(path.rsplit('\\').next().unwrap_or(&path).to_string())
}

/// `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS)`: no DLL taken from the current folder or from PATH
/// True when it took.
pub fn default_dll_directories() -> bool {
    // SAFETY: a process-wide setting with a fixed flag.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS) != 0 }
}

/// Your account's current environment, built fresh (`CreateEnvironmentBlock` with this process's token, nothing
/// inherited), so a tab opened days after Xiu started gets today's PATH. Names and values are kept as their
/// UTF-16 units.
pub fn account_environment() -> io::Result<Vec<(Wide, Wide)>> {
    use windows_sys::Win32::Security::{TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_QUERY};
    use windows_sys::Win32::System::Environment::{
        CreateEnvironmentBlock, DestroyEnvironmentBlock,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: this process's own token, for reading.
    if unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE,
            &mut token,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let token = Owned(token);
    let mut block: *mut c_void = std::ptr::null_mut();
    // SAFETY: Windows allocates the block; it is read up to its double NUL and destroyed below.
    if unsafe { CreateEnvironmentBlock(&mut block, token.0, FALSE) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let units = block as *const u16;
    let mut len = 0usize;
    // SAFETY: the block ends with two NULs.
    unsafe {
        while !(*units.add(len) == 0 && *units.add(len + 1) == 0) {
            len += 1;
        }
    }
    // SAFETY: `len + 2` units are inside the block.
    let slice = unsafe { std::slice::from_raw_parts(units, len + 2) };
    let vars = crate::env::parse_windows_block(slice);
    // SAFETY: made by CreateEnvironmentBlock, destroyed once.
    unsafe { DestroyEnvironmentBlock(block) };
    Ok(vars)
}

/// The system as [`crate::resolve`] asks it: the system folder from `GetSystemDirectoryW`, Program Files from
/// `SHGetKnownFolderPath`, and the variables of the environment the child will get (your account's current one).
pub struct SystemProbe;

impl crate::resolve::Probe for SystemProbe {
    fn system_dir(&self) -> Option<String> {
        use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
        let mut buf = vec![0u16; 512];
        // SAFETY: `buf` holds 512 units.
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        (n > 0 && n < buf.len()).then(|| String::from_utf16_lossy(&buf[..n]))
    }
    fn var(&self, name: &str) -> Option<String> {
        crate::env::lookup(&account_environment().ok()?, name)
    }
    fn program_files(&self) -> Option<String> {
        use windows_sys::Win32::System::Com::CoTaskMemFree;
        use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath};
        let mut path: windows_sys::core::PWSTR = std::ptr::null_mut();
        // SAFETY: a known folder's id; Windows allocates the path, freed below whatever the result.
        let hr = unsafe {
            SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, std::ptr::null_mut(), &mut path)
        };
        let text = (hr >= 0 && !path.is_null()).then(|| {
            // SAFETY: a NUL-ended string from Windows.
            unsafe {
                let n = (0..).take_while(|&i| *path.add(i) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(path, n))
            }
        });
        // SAFETY: allocated by SHGetKnownFolderPath (null is allowed).
        unsafe { CoTaskMemFree(path as *const c_void) };
        text
    }
    fn is_file(&self, path: &str) -> bool {
        // An alias of the Store (PowerShell 7 comes that way) starts, but cannot be opened to look at.
        let link = |path: &Path| path.symlink_metadata().is_ok_and(|m| m.is_file());
        Path::new(path).is_file() || link(path.as_ref())
    }
    fn own_dir(&self) -> Option<String> {
        let exe = std::env::current_exe().ok()?;
        Some(exe.parent()?.display().to_string())
    }
    fn current_dir(&self) -> Option<String> {
        Some(std::env::current_dir().ok()?.display().to_string())
    }
}

/// The names of this account's WSL distributions, from where WSL keeps them. `wsl.exe` is not asked: it would start.
pub fn wsl_distributions() -> Vec<String> {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW,
        RegOpenKeyExW,
    };
    let path = wide(r"Software\Microsoft\Windows\CurrentVersion\Lxss".as_ref());
    let mut root: HKEY = std::ptr::null_mut();
    // SAFETY: a NUL-ended path; the key is closed below.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut root) } != 0 {
        return Vec::new();
    }
    let mut names = Vec::new();
    for index in 0..64 {
        let mut key = [0u16; 256];
        let mut len = key.len() as u32;
        // SAFETY: `key` holds `len` units; the other outputs are not asked for.
        let found = unsafe {
            RegEnumKeyExW(
                root,
                index,
                key.as_mut_ptr(),
                &mut len,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if found != 0 {
            break;
        }
        let mut name = [0u16; 256];
        let mut bytes = std::mem::size_of_val(&name) as u32;
        let value = wide("DistributionName".as_ref());
        // SAFETY: `key` was ended with a NUL above; `name` holds `bytes` bytes.
        let read = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                name.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        let units = (bytes as usize / 2).saturating_sub(1);
        if read == 0 && units > 0 {
            names.push(String::from_utf16_lossy(&name[..units]));
        }
    }
    // SAFETY: opened above, closed once.
    unsafe { RegCloseKey(root) };
    names
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::JobObjects::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    use windows_sys::Win32::System::Threading::{
        CREATE_NEW_CONSOLE, CREATE_NO_WINDOW, DETACHED_PROCESS,
    };

    #[test]
    fn a_tab_is_created_suspended_with_its_block_and_never_with_a_console_of_its_own() {
        assert_eq!(
            CREATION_FLAGS,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED
        );
        for never in [CREATE_NO_WINDOW, DETACHED_PROCESS, CREATE_NEW_CONSOLE] {
            assert_eq!(CREATION_FLAGS & never, 0);
            for parent in [None, Some(0), Some(JOB_OBJECT_LIMIT_BREAKAWAY_OK)] {
                assert_eq!(creation_flags(parent) & never, 0);
            }
        }
    }

    /// Inside a launcher's job that allows it, the child leaves that job (so it does not die with Xiu); a job
    /// that does not allow it is never asked (the start would be refused).
    #[test]
    fn a_tab_breaks_away_from_xius_own_job_only_where_that_job_allows_it() {
        let kill_and_leave = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        assert_eq!(
            creation_flags(Some(kill_and_leave)),
            CREATION_FLAGS | CREATE_BREAKAWAY_FROM_JOB
        );
        assert_eq!(
            creation_flags(Some(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)),
            CREATION_FLAGS
        );
        assert_eq!(creation_flags(None), CREATION_FLAGS);
        // reading this process's own job starts nothing
        let _ = own_job_limits();
    }

    /// A tab with no job cannot be told idle: its processes are unknown, not none; an empty job reads as none.
    #[test]
    fn a_tab_without_a_job_is_unknown_and_an_empty_job_runs_nothing() {
        assert_eq!(running_in(None), None);
        let job = tab_job().unwrap();
        assert_eq!(running_in(Some(&job)), Some(Vec::new()));
        assert_eq!(job_processes(job.0, 1), Some(Vec::new()));
    }

    /// A process that cannot be opened (none has this number) is no helper: it counts as a program. What Windows says
    /// of real ones is in `tests/idle_helper.rs`.
    #[test]
    fn a_process_that_cannot_be_opened_counts_as_a_program() {
        let gone = process(u32::MAX);
        assert!(gone.name.is_empty() && !gone.idle_helper);
    }

    #[test]
    fn program_files_is_the_folder_windows_names() {
        use crate::resolve::Probe;
        let dir = SystemProbe.program_files().unwrap();
        assert!(crate::resolve::is_absolute(&dir), "{dir}");
    }

    #[test]
    fn the_job_lets_programs_leave_and_never_kills_them_when_xiu_ends() {
        assert_eq!(JOB_LIMITS, JOB_OBJECT_LIMIT_BREAKAWAY_OK);
        assert_eq!(JOB_LIMITS & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, 0);
    }

    #[test]
    fn a_tab_passes_no_flags() {
        assert_eq!(Flags::tab().raw(), 0);
    }

    #[test]
    fn inbox_uses_the_system_entry_points() {
        let api = Api::inbox();
        assert!(std::ptr::fn_addr_eq(
            api.create,
            CreatePseudoConsole as CreateFn
        ));
        assert!(std::ptr::fn_addr_eq(
            api.resize,
            ResizePseudoConsole as ResizeFn
        ));
        assert!(std::ptr::fn_addr_eq(
            api.close,
            ClosePseudoConsole as CloseFn
        ));
    }

    #[test]
    fn the_accounts_environment_is_read_and_its_block_written_back() {
        // reading the account's environment starts nothing: a token and a block
        let vars = account_environment().unwrap();
        assert!(crate::env::lookup(&vars, "SystemRoot").is_some());
        let block =
            crate::env::windows_block(&crate::env::windows_ssh_vars(&vars, &Default::default()));
        assert_eq!(block[block.len() - 2..], [0, 0]);
    }

    #[test]
    fn the_system_folder_comes_from_windows() {
        use crate::resolve::Probe;
        let dir = SystemProbe.system_dir().unwrap();
        assert!(crate::resolve::is_absolute(&dir) && dir.to_lowercase().ends_with("system32"));
    }
}
