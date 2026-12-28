//! Windows: WinHTTP, which brings the system's certificates, proxies and protocols.
//!
//! It runs in its asynchronous form, for that is the only one in which another thread may end a request. Its callback
//! puts each event into a channel; the stop puts one there too, and the calling thread waits for whichever comes first.

use super::{Certificate, Error, Framing, Hop, Receiver, Stop, is_loopback};
use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{Receiver as Events, Sender, channel};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::Win32::Security::Cryptography::{CERT_CONTEXT, CertFreeCertificateContext};

const BUFFER: usize = 64 * 1024;

enum Event {
    /// The connection is there, with its encryption, and the request goes out.
    Sending,
    Sent,
    Headers,
    Available(u32),
    Read(u32),
    /// Why the certificate is refused; the error itself follows.
    Refused(u32),
    Failed(u32),
    Stopped,
}

/// What belongs to a request until WinHTTP says that it is closed: only then may the buffer go.
struct Context {
    events: Sender<Event>,
    buffer: UnsafeCell<Box<[u8]>>,
}

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Result<Handle, Error> {
        if raw.is_null() {
            Err(last_error())
        } else {
            Ok(Handle(raw))
        }
    }

    fn set<T>(&self, option: u32, value: &T) -> Result<(), Error> {
        // SAFETY: the option's value is read from `value` during the call, with its own size.
        done(unsafe {
            WinHttpSetOption(
                self.0,
                option,
                (&raw const *value).cast(),
                size_of::<T>() as u32,
            )
        })
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: this is the one owner of a handle that WinHTTP gave out.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

pub(crate) fn get(hop: &Hop<'_>, receiver: &mut Receiver<'_>) -> Result<(), Error> {
    let limits = hop.settings.limits;
    let connect_by = Instant::now() + limits.connect;
    let secure = hop.address.scheme() == "https";
    let agent = wide(&super::user_agent());
    let host = wide(hop.address.host_str().ok_or(Error::BadAddress)?);
    let port = hop
        .address
        .port_or_known_default()
        .ok_or(Error::BadAddress)?;
    let verb = wide("GET");
    let target = wide(hop.target());
    // A proxy would look for the page on its own computer.
    let proxy = hop.settings.proxy.as_deref().map(wide);
    let access = if proxy.is_some() {
        WINHTTP_ACCESS_TYPE_NAMED_PROXY
    } else if is_loopback(hop.address) {
        WINHTTP_ACCESS_TYPE_NO_PROXY
    } else {
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
    };

    // Dropped in the reverse order: the request first.
    // SAFETY: the strings end with a zero and outlive the calls, which copy them.
    let session = Handle::new(unsafe {
        let proxy = proxy.as_ref().map_or(null(), |proxy| proxy.as_ptr());
        WinHttpOpen(agent.as_ptr(), access, proxy, null(), WINHTTP_FLAG_ASYNC)
    })?;
    let (connect, silent) = (milliseconds(limits.connect), milliseconds(limits.silent));
    // SAFETY: a handle and four numbers.
    done(unsafe { WinHttpSetTimeouts(session.0, connect, connect, silent, silent) })?;
    // Not on the oldest systems, which then try one address after the other.
    let _ = session.set(WINHTTP_OPTION_IPV6_FAST_FALLBACK, &1u32);
    // SAFETY: as above.
    let connection = Handle::new(unsafe { WinHttpConnect(session.0, host.as_ptr(), port, 0) })?;
    let flags = WINHTTP_FLAG_ESCAPE_DISABLE
        | WINHTTP_FLAG_ESCAPE_DISABLE_QUERY
        | if secure { WINHTTP_FLAG_SECURE } else { 0 };
    // SAFETY: as above; the null pointers mean HTTP/1.1, no referrer and no list of types.
    let request = Handle::new(unsafe {
        WinHttpOpenRequest(
            connection.0,
            verb.as_ptr(),
            target.as_ptr(),
            null(),
            null(),
            null(),
            flags,
        )
    })?;

    request.set(
        WINHTTP_OPTION_DISABLE_FEATURE,
        &(WINHTTP_DISABLE_COOKIES
            | WINHTTP_DISABLE_REDIRECTS
            | WINHTTP_DISABLE_AUTHENTICATION
            | WINHTTP_DISABLE_KEEP_ALIVE),
    )?;
    // Never the user's own name and password, not even inside a company's network.
    request.set(
        WINHTTP_OPTION_AUTOLOGON_POLICY,
        &WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
    )?;
    request.set(
        WINHTTP_OPTION_MAX_RESPONSE_HEADER_SIZE,
        &(limits.headers as u32),
    )?;
    if secure {
        // SAFETY: a null pointer of length 0 is WinHTTP's own word for "no client certificate".
        done(unsafe {
            WinHttpSetOption(request.0, WINHTTP_OPTION_CLIENT_CERT_CONTEXT, null(), 0)
        })?;
    }
    for (name, value) in &hop.headers {
        // The session's name is already the user agent, and WinHTTP itself says that the connection closes.
        if matches!(*name, "User-Agent" | "Connection") {
            continue;
        }
        let line = wide(&format!("{name}: {value}"));
        // SAFETY: the length is that of the line without its zero.
        done(unsafe {
            WinHttpAddRequestHeaders(
                request.0,
                line.as_ptr(),
                line.len() as u32 - 1,
                WINHTTP_ADDREQ_FLAG_ADD,
            )
        })?;
    }

    let (sender, events) = channel();
    let stopped = sender.clone();
    let _hooked = hop.stop.hook(move || {
        let _ = stopped.send(Event::Stopped);
    });
    let buffer = UnsafeCell::new(vec![0; BUFFER].into_boxed_slice());
    let context = Box::into_raw(Box::new(Context {
        events: sender,
        buffer,
    }));
    // From here on the callback frees the context, at the last event of the request.
    if let Err(error) = request.set(WINHTTP_OPTION_CONTEXT_VALUE, &(context as usize)) {
        // SAFETY: WinHTTP did not take it, so nobody else has it.
        drop(unsafe { Box::from_raw(context) });
        return Err(error);
    }
    // More than is used here, but the last event of a handle, which frees the context, has no name in windows-sys.
    let wanted = WINHTTP_CALLBACK_FLAG_ALL_NOTIFICATIONS;
    // SAFETY: `callback` has the signature that WinHTTP asks for and lives as long as the program.
    let before = unsafe { WinHttpSetStatusCallback(request.0, Some(callback), wanted, 0) };
    if before.map(|before| before as usize) == Some(usize::MAX) {
        let error = last_error();
        // SAFETY: without a callback nobody else has it.
        drop(unsafe { Box::from_raw(context) });
        return Err(error);
    }
    // SAFETY: the context stays until the request is closed, which is after the last use of `buffer` in this function.
    let buffer = unsafe { (*(*context).buffer.get()).as_mut_ptr() };
    let mut waiting = Waiting {
        events,
        stop: hop.stop,
        refused: 0,
    };

    // SAFETY: no headers and no body are given along.
    done(unsafe { WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, context as usize) })?;
    // A proxy that answers by itself makes it `Sent` at once.
    let sent = waiting.wait(connect_by, Error::ConnectTooSlow, |event| match event {
        Event::Sending => Some(false),
        Event::Sent => Some(true),
        _ => None,
    })?;

    let head_by = Instant::now() + limits.silent;
    if !sent {
        // WinHTTP may report this only when the headers are there, so it counts to their time.
        waiting.wait(head_by, Error::Silent, |event| {
            matches!(event, Event::Sent).then_some(())
        })?;
    }
    // SAFETY: a handle and the null pointer that the function asks for.
    done(unsafe { WinHttpReceiveResponse(request.0, null_mut()) })?;
    waiting.wait(head_by, Error::Silent, |event| {
        matches!(event, Event::Headers).then_some(())
    })?;
    let framing = receiver.head(&headers(&request)?)?;
    // WinHTTP gives the answer of a proxy that did not open the way like one of the server's, whose certificate
    // nobody has seen then.
    if secure && !has_certificate(&request) {
        return Err(Error::ProxyRefused);
    }
    if framing == Framing::Empty {
        return Ok(());
    }

    let mut received = 0;
    loop {
        // First the question how much there is: a read by itself could wait until the whole buffer is full.
        // SAFETY: the null pointer means that the callback gets the number.
        done(unsafe { WinHttpQueryDataAvailable(request.0, null_mut()) })?;
        let silent_by = Instant::now() + limits.silent;
        let available = waiting.wait(silent_by, Error::Silent, |event| match event {
            Event::Available(count) => Some(count),
            _ => None,
        })?;
        if available == 0 {
            break;
        }
        let most = available.min(BUFFER as u32);
        // SAFETY: the buffer has `BUFFER` bytes and belongs to the context, which outlives the read.
        done(unsafe { WinHttpReadData(request.0, buffer.cast(), most, null_mut()) })?;
        let count = waiting.wait(silent_by, Error::Silent, |event| match event {
            Event::Read(count) => Some(count),
            _ => None,
        })?;
        if count == 0 {
            break;
        }
        // SAFETY: WinHTTP has filled `count` bytes and is done with the buffer until the next read.
        receiver.body(unsafe { std::slice::from_raw_parts(buffer, count.min(most) as usize) })?;
        received += u64::from(count);
    }
    match framing {
        // WinHTTP takes the end of the connection for the end of the page, whatever the length says.
        Framing::Length(length) if length != received => Err(Error::CutOff),
        _ => Ok(()),
    }
}

/// WinHTTP's events, on threads of its own. The context comes with each of them and is freed with the last.
unsafe extern "system" fn callback(
    _: *mut c_void,
    context: usize,
    status: u32,
    info: *mut c_void,
    length: u32,
) {
    let context = context as *mut Context;
    if context.is_null() {
        return;
    }
    if status == WINHTTP_CALLBACK_STATUS_HANDLE_CLOSING {
        // SAFETY: the last event of the request; `get` uses the context no more once it has closed the handle.
        drop(unsafe { Box::from_raw(context) });
        return;
    }
    // SAFETY: for these events WinHTTP documents what `info` points to, and it is there during the call.
    let event = unsafe {
        match status {
            WINHTTP_CALLBACK_STATUS_SENDING_REQUEST => Event::Sending,
            WINHTTP_CALLBACK_STATUS_SENDREQUEST_COMPLETE => Event::Sent,
            WINHTTP_CALLBACK_STATUS_HEADERS_AVAILABLE => Event::Headers,
            WINHTTP_CALLBACK_STATUS_DATA_AVAILABLE => {
                Event::Available(info.cast::<u32>().read_unaligned())
            }
            WINHTTP_CALLBACK_STATUS_READ_COMPLETE => Event::Read(length),
            WINHTTP_CALLBACK_STATUS_SECURE_FAILURE => {
                Event::Refused(info.cast::<u32>().read_unaligned())
            }
            WINHTTP_CALLBACK_STATUS_REQUEST_ERROR => {
                Event::Failed(info.cast::<WINHTTP_ASYNC_RESULT>().read_unaligned().dwError)
            }
            _ => return,
        }
    };
    // SAFETY: the context is there until the last event. Nobody listens any more if `get` has returned.
    let _ = unsafe { (*context).events.send(event) };
}

struct Waiting<'a> {
    events: Events<Event>,
    stop: &'a Stop,
    refused: u32,
}

impl Waiting<'_> {
    /// Until `wanted` takes an event, or `late` at the time `by`.
    fn wait<T>(
        &mut self,
        by: Instant,
        late: Error,
        wanted: impl Fn(Event) -> Option<T>,
    ) -> Result<T, Error> {
        loop {
            // The stop goes before what is still in the channel.
            if self.stop.is_stopped() {
                return Err(Error::Stopped);
            }
            match self
                .events
                .recv_timeout(by.saturating_duration_since(Instant::now()))
            {
                Err(_) => return Err(late),
                Ok(Event::Stopped) => return Err(Error::Stopped),
                Ok(Event::Refused(why)) => self.refused = why,
                Ok(Event::Failed(ERROR_WINHTTP_SECURE_FAILURE)) => {
                    return Err(Error::Certificate(refusal(self.refused)));
                }
                Ok(Event::Failed(ERROR_WINHTTP_TIMEOUT)) => return Err(late),
                Ok(Event::Failed(code)) => return Err(plain(code)),
                Ok(event) => {
                    if let Some(value) = wanted(event) {
                        return Ok(value);
                    }
                }
            }
        }
    }
}

/// Whether the answer came from a server that showed a certificate, which WinHTTP has checked before it asked.
fn has_certificate(request: &Handle) -> bool {
    let mut certificate: *const CERT_CONTEXT = null();
    let mut size = size_of_val(&certificate) as u32;
    // SAFETY: the option gives one pointer, for which there is room; the caller has to free what it points to.
    unsafe {
        let there = WinHttpQueryOption(
            request.0,
            WINHTTP_OPTION_SERVER_CERT_CONTEXT,
            (&raw mut certificate).cast(),
            &mut size,
        ) != 0
            && !certificate.is_null();
        if there {
            CertFreeCertificateContext(certificate);
        }
        there
    }
}

/// The status line and the headers as the server wrote them.
fn headers(request: &Handle) -> Result<Vec<u8>, Error> {
    let mut size = 0u32;
    // SAFETY: without a buffer the call only writes the size in bytes that it needs.
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_RAW_HEADERS_CRLF,
            null(),
            null_mut(),
            &mut size,
            null_mut(),
        )
    };
    let mut text = vec![0u16; size as usize / 2 + 1];
    size = (text.len() * 2) as u32;
    // SAFETY: the buffer has `size` bytes.
    done(unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_RAW_HEADERS_CRLF,
            null(),
            text.as_mut_ptr().cast(),
            &mut size,
            null_mut(),
        )
    })?;
    text.truncate(size as usize / 2);
    Ok(String::from_utf16_lossy(&text).into_bytes())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn milliseconds(time: Duration) -> i32 {
    i32::try_from(time.as_millis()).unwrap_or(i32::MAX)
}

fn done(result: i32) -> Result<(), Error> {
    if result == 0 {
        Err(last_error())
    } else {
        Ok(())
    }
}

fn last_error() -> Error {
    // SAFETY: reads the thread's own error number.
    plain(unsafe { GetLastError() })
}

fn refusal(flags: u32) -> Certificate {
    let has = |flag| flags & flag != 0;
    if has(WINHTTP_CALLBACK_STATUS_FLAG_INVALID_CA) {
        Certificate::Unknown
    } else if has(WINHTTP_CALLBACK_STATUS_FLAG_CERT_CN_INVALID) {
        Certificate::OtherName
    } else if has(WINHTTP_CALLBACK_STATUS_FLAG_CERT_DATE_INVALID) {
        Certificate::Expired
    } else {
        Certificate::Bad
    }
}

fn plain(code: u32) -> Error {
    match code {
        ERROR_WINHTTP_NAME_NOT_RESOLVED | ERROR_WINHTTP_CANNOT_CONNECT => Error::NoConnection,
        ERROR_WINHTTP_TIMEOUT => Error::Silent,
        ERROR_WINHTTP_CONNECTION_ERROR => Error::CutOff,
        ERROR_WINHTTP_SECURE_FAILURE => Error::Certificate(Certificate::Bad),
        ERROR_WINHTTP_SECURE_CHANNEL_ERROR | ERROR_WINHTTP_CLIENT_AUTH_CERT_NEEDED => {
            Error::NotSecure
        }
        ERROR_WINHTTP_HEADER_SIZE_OVERFLOW | ERROR_WINHTTP_HEADER_COUNT_EXCEEDED => {
            Error::HeadersTooLarge
        }
        ERROR_WINHTTP_INVALID_SERVER_RESPONSE => Error::BadAnswer("it does not follow HTTP"),
        code => Error::System(code),
    }
}
