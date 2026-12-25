//! Private session and accessibility connections. During registration the
//! registry may call us (especially to set Application.Id) before replying.
use super::Transport;
use super::{
    map::{App, ROOT, View},
    wire::*,
};
use std::io::Result;
use std::time::{Duration, Instant};

const A11Y: &str = "org.a11y.Bus";
const PATH: &str = "/org/a11y/bus";
const STATUS: &str = "org.a11y.Status";
const REGISTRY: &str = "org.a11y.atspi.Registry";
const DBUS_PATH: &str = "/org/freedesktop/DBus";

pub(super) struct Bus<S> {
    pub io: S,
    pub name: String,
    serial: u32,
}
impl<S: Transport> Bus<S> {
    pub fn open(mut io: S, uid: u32) -> Result<Self> {
        io.begin();
        let mut request = String::from("\0AUTH EXTERNAL ");
        for ch in uid.to_string().bytes() {
            request.push_str(&format!("{ch:02x}"))
        }
        request.push_str("\r\n");
        io.write_all(request.as_bytes())?;
        let mut line = [0; 37];
        io.read_exact(&mut line)?;
        check(
            line.starts_with(b"OK ")
                && line.ends_with(b"\r\n")
                && line[3..35].iter().all(u8::is_ascii_hexdigit),
        )?;
        io.write_all(b"BEGIN\r\n")?;
        let mut bus = Self {
            io,
            name: String::new(),
            serial: 0,
        };
        let reply = bus.call(Message::call(BUS, DBUS_PATH, BUS, "Hello", ""), "s")?;
        let name = reply.cursor().string()?;
        check(unique(name) && reply.sender == BUS && reply.destination == name)?;
        bus.name = name.into();
        Ok(bus)
    }
    pub fn send(&mut self, m: &Message) -> Result<u32> {
        self.io.begin();
        self.serial = self.serial.wrapping_add(1).max(1);
        m.send(&mut self.io, self.serial)?;
        Ok(self.serial)
    }
    pub fn read(&mut self) -> Result<Message> {
        self.io.begin();
        let m = Message::read(&mut self.io)?;
        check(
            !m.sender.is_empty()
                && (self.name.is_empty()
                    || m.destination == self.name
                    || m.kind == 4 && m.destination.is_empty()),
        )?;
        Ok(m)
    }
    fn call(&mut self, q: Message, sig: &str) -> Result<Message> {
        let serial = self.send(&q)?;
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            let m = self.read()?;
            match m.kind {
                4 if m.interface == BUS && m.member == "NameAcquired" => continue,
                1 => self.respond(&m, &m.failure("UnknownMethod"))?,
                2 if m.reply == serial
                    && m.signature == sig
                    && (q.destination != BUS || m.sender == BUS) =>
                {
                    return Ok(m);
                }
                _ => return Err(bad()),
            }
        }
        Err(bad())
    }
    fn subscribe(&mut self, rule: &str) -> Result<()> {
        let mut q = Message::call(BUS, DBUS_PATH, BUS, "AddMatch", "s");
        q.body.string(rule);
        self.call(q, "")?;
        Ok(())
    }
    fn watch(&mut self, name: &str) -> Result<()> {
        self.subscribe(&format!(
            "type='signal',sender='{BUS}',interface='{BUS}',member='NameOwnerChanged',arg0='{name}'"
        ))
    }
    pub fn monitor(&mut self) -> Result<Status> {
        // Subscribe before the initial snapshot. If an owner changes
        // during setup, restart rather than sleeping on stale status.
        self.watch(A11Y)?;
        self.subscribe("type='signal',sender='org.a11y.Bus',path='/org/a11y/bus',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',arg0='org.a11y.Status'")?;
        let mut q = Message::call(A11Y, PATH, PROPS, "GetAll", "s");
        q.body.string(STATUS);
        let m = self.call(q, "a{sv}")?;
        check(unique(&m.sender))?;
        let mut status = Status {
            owner: m.sender.clone(),
            ..Status::default()
        };
        status.update(m.cursor())?;
        Ok(status)
    }
    pub fn address(&mut self, status: &Status) -> Result<String> {
        let m = self.call(Message::call(A11Y, PATH, A11Y, "GetAddress", ""), "s")?;
        check(m.sender == status.owner)?;
        Ok(m.cursor().string()?.into())
    }
    fn respond(&mut self, q: &Message, m: &Message) -> Result<()> {
        if q.flags & 1 == 0 {
            self.send(m)?;
        }
        Ok(())
    }
    pub fn serve(&mut self, q: &Message, view: &View<'_>) -> Result<Option<i32>> {
        if q.kind == 4 {
            check(
                !(q.sender == BUS
                    && q.member == "NameOwnerChanged"
                    && q.signature == "sss"
                    && q.cursor().string()? == REGISTRY),
            )?;
            return Ok(None);
        }
        if q.kind != 1 {
            return Ok(None);
        }
        if q.path == ROOT && q.interface == PROPS && q.member == "Set" && q.signature == "ssv" {
            let mut c = q.cursor();
            if c.string()? == "org.a11y.atspi.Application" && c.string()? == "Id" && c.sig()? == "i"
            {
                if view.app.desktop.0 != REGISTRY && view.app.desktop.0 != q.sender {
                    self.respond(q, &q.failure("AccessDenied"))?;
                    return Ok(None);
                }
                let id = c.i()?;
                self.respond(q, &q.answer(""))?;
                return Ok(Some(id));
            }
        }
        let m = view.answer(q)?;
        self.respond(q, &m)?;
        Ok(None)
    }
    pub fn embed(&mut self, link: &super::Link, origin: Option<(i32, i32)>) -> Result<App> {
        let mut app = App {
            name: self.name.clone(),
            desktop: (REGISTRY.into(), ROOT.into()),
            id: 0,
        };
        self.watch(REGISTRY)?;
        let mut q = Message::call(REGISTRY, ROOT, "org.a11y.atspi.Socket", "Embed", "(so)");
        q.body.object(&self.name, ROOT);
        let serial = self.send(&q)?;
        let mut assigned_by = None;
        let until = Instant::now() + Duration::from_secs(4);
        while Instant::now() < until {
            let m = self.read()?;
            if m.reply == serial && matches!(m.kind, 2 | 3) {
                check(m.kind == 2 && m.signature == "(so)" && unique(&m.sender))?;
                let mut c = m.cursor();
                let name = c.string()?;
                check(name == m.sender || name == REGISTRY)?;
                check(assigned_by.is_none_or(|owner: String| owner == m.sender))?;
                app.desktop = (m.sender.clone(), c.string()?.into());
                return Ok(app);
            }
            if m.kind == 4
                && m.sender == BUS
                && m.member == "NameOwnerChanged"
                && m.signature == "sss"
            {
                // The Embed call itself can activate the registry.
                let mut c = m.cursor();
                if c.string()? == REGISTRY && c.string()?.is_empty() {
                    continue;
                }
            }
            let tree = link.tree().ok_or_else(bad)?;
            if let Some(id) = self.serve(
                &m,
                &View {
                    tree: &tree,
                    link,
                    app: &app,
                    origin,
                },
            )? {
                app.id = id;
                assigned_by = Some(m.sender);
            }
        }
        Err(bad())
    }
}

#[derive(Default)]
pub(super) struct Status {
    owner: String,
    enabled: bool,
    reader: bool,
}
impl Status {
    pub fn active(&self) -> bool {
        self.enabled && self.reader
    }
    fn update(&mut self, mut c: Cursor<'_>) -> Result<()> {
        let mut props = c.array(8)?;
        while !props.done() {
            props.align(8)?;
            let key = props.string()?;
            let sig = props.sig()?;
            match key {
                "IsEnabled" | "ScreenReaderEnabled" => {
                    check(sig == "b")?;
                    let on = props.u()? != 0;
                    if key == "IsEnabled" {
                        self.enabled = on
                    } else {
                        self.reader = on
                    }
                }
                _ => props.skip(sig)?,
            }
        }
        // An invalidation requires a fresh GetAll on the next connection.
        if !c.done() {
            check(c.array(4)?.done())?
        }
        Ok(())
    }
    pub fn receive<S: Transport>(&mut self, bus: &mut Bus<S>) -> Result<()> {
        let m = bus.read()?;
        if m.kind == 1 {
            return bus.respond(&m, &m.failure("UnknownMethod"));
        }
        if m.kind != 4 {
            return Ok(());
        }
        if m.sender == BUS && m.member == "NameOwnerChanged" {
            return Err(bad());
        }
        if m.sender == self.owner
            && m.path == PATH
            && m.interface == PROPS
            && m.member == "PropertiesChanged"
        {
            check(m.signature == "sa{sv}as")?;
            let mut c = m.cursor();
            if c.string()? == STATUS {
                self.update(c)?
            }
        }
        Ok(())
    }
}
