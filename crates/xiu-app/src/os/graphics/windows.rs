//! Windows' performance counters `GPU Engine`, which the Task Manager shows too: one for each engine of each card and
//! each program that uses it, named `pid_4242_luid_0x00000000_0x0000D1F2_phys_0_eng_3_engtype_VideoDecode`.

/// The counters of the card with this LUID. Windows leaves out the others before it hands them over.
fn path(luid: u64) -> String {
    format!(r"\GPU Engine(*{}*)\Running Time", named(luid))
}

fn named(luid: u64) -> String {
    format!("luid_0x{:08X}_0x{:08X}_", luid >> 32, luid & 0xffff_ffff)
}

/// The program and the engine of a counter, if it is one of the card whose name is `card` ([`named`]).
fn counted(name: &str, card: &str) -> Option<(u32, u32)> {
    let (pid, rest) = name.strip_prefix("pid_")?.split_once('_')?;
    let start = rest.get(..card.len())?;
    let rest = &rest[card.len()..];
    let (phys, rest) = rest.strip_prefix("phys_")?.split_once("_eng_")?;
    let engine = rest.split('_').next()?;
    let engine =
        u32::from(phys.parse::<u16>().ok()?) << 16 | u32::from(engine.parse::<u16>().ok()?);
    let pid = pid.parse().ok()?;
    start.eq_ignore_ascii_case(card).then_some((pid, engine))
}

#[cfg(windows)]
pub(crate) use system::Counters;

#[cfg(windows)]
mod system {
    use super::super::{Reading, Source, Spent};
    use super::{counted, named, path};
    use std::time::Instant;
    use windows_sys::Win32::System::Performance::{
        PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
        PDH_RAW_COUNTER_ITEM_W, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
        PdhGetRawCounterArrayW, PdhOpenQueryW,
    };
    use xiu_render::CardId;

    pub(crate) struct Counters {
        query: PDH_HQUERY,
        counter: PDH_HCOUNTER,
        card: String,
        began: Instant,
        /// Room for the counters with their names, aligned for them.
        room: Vec<u64>,
    }

    // SAFETY: the two handles belong to this value alone, and Windows does not tie them to a thread.
    unsafe impl Send for Counters {}

    impl Counters {
        /// The raw counters of the last collection, as many as there are.
        fn list(&mut self) -> Option<&[PDH_RAW_COUNTER_ITEM_W]> {
            // Once more for each time that the room was too small: programs come and go meanwhile.
            for _ in 0..3 {
                let mut size = u32::try_from(self.room.len() * 8).ok()?;
                let mut count = 0;
                let items = self.room.as_mut_ptr().cast::<PDH_RAW_COUNTER_ITEM_W>();
                // SAFETY: the counter is open, and `size` is the size of the room in bytes.
                let told =
                    unsafe { PdhGetRawCounterArrayW(self.counter, &mut size, &mut count, items) };
                match told {
                    0 if count > 0 => {
                        // SAFETY: Windows wrote that many items to the start of the room, which is aligned for them
                        // and is not touched while the list is borrowed.
                        return Some(unsafe { std::slice::from_raw_parts(items, count as usize) });
                    }
                    // Windows does not promise that the size it wants is the right one then.
                    PDH_MORE_DATA => {
                        let room = (size as usize / 8 + 512).max(2 * self.room.len());
                        self.room.resize(room, 0);
                    }
                    _ => return None,
                }
            }
            None
        }
    }

    impl Source for Counters {
        fn open(card: &CardId) -> Option<Self> {
            let CardId::Luid(luid) = card else {
                return None;
            };
            let mut query = std::ptr::null_mut();
            // SAFETY: the pointer is valid for the call; without a source the query is of what goes on now.
            if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) } != 0 {
                return None;
            }
            // From here on the query is closed with the value.
            let mut counters = Self {
                query,
                counter: std::ptr::null_mut(),
                card: named(*luid),
                began: Instant::now(),
                room: vec![0; 1024],
            };
            let path: Vec<u16> = path(*luid).encode_utf16().chain([0]).collect();
            // SAFETY: the query is open, the path ends in a zero, and both pointers are valid for the call.
            let added =
                unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counters.counter) };
            (added == 0).then_some(counters)
        }

        fn read(&mut self) -> Option<Reading> {
            // SAFETY: the query is open.
            if unsafe { PdhCollectQueryData(self.query) } != 0 {
                return None;
            }
            // The counters are in units of 100 ns. The first collection can take long, so the time is that after it.
            let whole = u64::try_from(self.began.elapsed().as_nanos() / 100).ok()?;
            let (card, own) = (self.card.clone(), std::process::id());
            let spent = |item: &PDH_RAW_COUNTER_ITEM_W| {
                let raw = &item.RawValue;
                if ![PDH_CSTATUS_VALID_DATA, PDH_CSTATUS_NEW_DATA].contains(&raw.CStatus) {
                    return None;
                }
                // SAFETY: Windows wrote the name behind the items, with a zero at its end, and it is still there.
                let name = unsafe {
                    let len = (0..).take_while(|&at| *item.szName.add(at) != 0).count();
                    String::from_utf16_lossy(std::slice::from_raw_parts(item.szName, len))
                };
                let (pid, engine) = counted(&name, &card)?;
                Some(Spent {
                    who: pid.into(),
                    engine,
                    own: pid == own,
                    busy: u64::try_from(raw.FirstValue).ok()?,
                    whole,
                })
            };
            let engines: Vec<Spent> = self.list()?.iter().filter_map(spent).collect();
            (!engines.is_empty()).then(|| Reading {
                engines,
                ..Reading::default()
            })
        }
    }

    impl Drop for Counters {
        fn drop(&mut self) {
            // SAFETY: the query is open, and its counter is not used after this.
            unsafe { PdhCloseQuery(self.query) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two cards of one name in one computer: only the LUID parts them, whatever Windows hands over.
    #[test]
    fn a_counter_counts_only_for_the_card_with_its_luid() {
        let luid = 0x0000_0001_0001_52F4;
        assert_eq!(
            path(luid),
            r"\GPU Engine(*luid_0x00000001_0x000152F4_*)\Running Time"
        );
        let card = named(luid);
        let count = |name: &str| counted(name, &card);
        let on = |name: &str| format!("pid_4242_luid_{name}_phys_0_eng_3_engtype_VideoDecode");
        assert_eq!(count(&on("0x00000001_0x000152F4")), Some((4242, 3)));
        assert_eq!(count(&on("0x00000001_0x000152f4")), Some((4242, 3)));
        assert_eq!(count(&on("0x00000000_0x000152F4")), None);
        assert_eq!(count(&on("0x00000001_0x000152F5")), None);
        // Two cards that work as one have engines of the same number.
        let second = "pid_7_luid_0x00000001_0x000152F4_phys_1_eng_3_engtype_3D";
        assert_eq!(count(second), Some((7, 1 << 16 | 3)));
        for odd in [
            "",
            "pid_",
            "pid_7_luid_0x00000001",
            "pid_x_luid_0x00000001_0x000152F4_phys_0_eng_3_engtype_3D",
            "pid_7_luid_0x00000001_0x000152F4_phys_0",
            "pid_7_luid_0x00000001_0x000152ä4_phys_0_eng_3_engtype_3D",
        ] {
            assert_eq!(count(odd), None, "{odd:?}");
        }
    }
}
