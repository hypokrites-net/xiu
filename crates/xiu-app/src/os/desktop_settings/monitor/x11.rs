use x11rb::connection::Connection;
use x11rb::errors::ConnectionError;
use x11rb::protocol::{
    Event,
    xfixes::{ConnectionExt as _, SelectionEventMask},
    xproto::{Atom, ChangeWindowAttributesAux, ConnectionExt, EventMask, Window},
};
use x11rb::rust_connection::RustConnection;
use xiu_core::linux::settings::{MAX_BYTES, Settings, xsettings};

pub(super) struct XSettings {
    pub(super) conn: RustConnection,
    watch: Watch,
}

struct Watch {
    root: Window,
    selection: Atom,
    manager: Atom,
    property: Atom,
    owner: Window,
}

impl XSettings {
    pub fn connect() -> Option<Self> {
        std::env::var_os("DISPLAY").filter(|v| !v.is_empty())?;
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        let atom = |name: &[u8]| Some(conn.intern_atom(false, name).ok()?.reply().ok()?.atom);
        let selection = atom(format!("_XSETTINGS_S{screen}").as_bytes())?;
        let manager = atom(b"MANAGER")?;
        let property = atom(b"_XSETTINGS_SETTINGS")?;

        // Listen before querying the owner, even when no manager exists yet.
        // XFixes also catches a manager giving up ownership without exiting.
        let attrs = ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY);
        conn.change_window_attributes(root, &attrs)
            .ok()?
            .check()
            .ok()?;
        if let Ok(version) = conn.xfixes_query_version(1, 0)
            && version.reply().is_ok()
        {
            let mask = SelectionEventMask::SET_SELECTION_OWNER
                | SelectionEventMask::SELECTION_WINDOW_DESTROY
                | SelectionEventMask::SELECTION_CLIENT_CLOSE;
            if let Ok(cookie) = conn.xfixes_select_selection_input(root, selection, mask) {
                let _ = cookie.check();
            }
        }
        Some(Self {
            conn,
            watch: Watch {
                root,
                selection,
                manager,
                property,
                owner: 0,
            },
        })
    }

    fn subscribe(&self, window: Window, mask: EventMask) -> Option<()> {
        let attrs = ChangeWindowAttributesAux::new().event_mask(mask);
        self.conn
            .change_window_attributes(window, &attrs)
            .ok()?
            .check()
            .ok()
    }

    pub fn read(&mut self) -> Option<Settings> {
        let owner = self
            .conn
            .get_selection_owner(self.watch.selection)
            .ok()?
            .reply()
            .ok()?
            .owner;
        if owner != self.watch.owner {
            if self.watch.owner != 0 {
                self.subscribe(self.watch.owner, EventMask::NO_EVENT);
            }
            self.watch.owner = 0;
            if owner == 0 || owner == self.watch.root {
                return None;
            }
            self.subscribe(
                owner,
                EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY,
            )?;
            self.watch.owner = owner;
        }
        if owner == 0 {
            return None;
        }
        let reply = self
            .conn
            .get_property(
                false,
                owner,
                self.watch.property,
                self.watch.property,
                0,
                (MAX_BYTES / 4) as u32,
            )
            .ok()?
            .reply()
            .ok()?;
        if reply.type_ != self.watch.property || reply.format != 8 || reply.bytes_after != 0 {
            return None;
        }
        xsettings(&reply.value)
    }

    pub fn changed(&mut self) -> Result<bool, ConnectionError> {
        let mut dirty = false;
        while let Some(event) = self.conn.poll_for_event()? {
            dirty |= self.watch.notice(event);
        }
        Ok(dirty)
    }
}

impl Watch {
    fn notice(&mut self, event: Event) -> bool {
        match event {
            Event::ClientMessage(e) => {
                e.window == self.root
                    && e.type_ == self.manager
                    && e.format == 32
                    && e.data.as_data32()[1] == self.selection
            }
            Event::XfixesSelectionNotify(e) => e.selection == self.selection,
            Event::DestroyNotify(e) if e.window == self.owner => {
                // A replacement can reuse the same XID. Always subscribe again.
                self.owner = 0;
                true
            }
            Event::PropertyNotify(e) => e.window == self.owner && e.atom == self.property,
            _ => false,
        }
    }
}

#[cfg(test)]
#[test]
fn only_the_current_manager_and_selection_trigger_a_reread() {
    use x11rb::protocol::xproto::{ClientMessageEvent, DestroyNotifyEvent, PropertyNotifyEvent};
    let mut watch = Watch {
        root: 1,
        selection: 2,
        manager: 3,
        property: 4,
        owner: 5,
    };
    let change = |window| {
        Event::PropertyNotify(PropertyNotifyEvent {
            window,
            atom: 4,
            ..Default::default()
        })
    };
    let announce = |selection| {
        Event::ClientMessage(ClientMessageEvent::new(
            32,
            1,
            3u32,
            [0, selection, 6, 0, 0],
        ))
    };
    assert!(watch.notice(change(5)));
    assert!(watch.notice(Event::DestroyNotify(DestroyNotifyEvent {
        window: 5,
        ..Default::default()
    })));
    assert_eq!(watch.owner, 0);
    assert!(!watch.notice(change(5)));
    assert!(!watch.notice(announce(7)));
    assert!(watch.notice(announce(2)));
    watch.owner = 6;
    assert!(!watch.notice(change(5)));
    assert!(watch.notice(change(6)));
}
