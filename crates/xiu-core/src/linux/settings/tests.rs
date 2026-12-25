use super::*;

fn property(little: bool, serial: u32) -> Vec<u8> {
    let word = |n: u32| {
        if little {
            n.to_le_bytes()
        } else {
            n.to_be_bytes()
        }
    };
    let mut data = vec![u8::from(!little), 0, 0, 0];
    data.extend(word(serial));
    data.extend(word(3));
    for (kind, name) in [
        (0, "Gtk/EnableAnimations"),
        (2, "Test/Colour"),
        (1, "Net/ThemeName"),
    ] {
        data.extend([kind, 0]);
        let len = name.len() as u16;
        data.extend(if little {
            len.to_le_bytes()
        } else {
            len.to_be_bytes()
        });
        data.extend(name.as_bytes());
        data.resize(data.len().next_multiple_of(4), 0);
        data.extend(word(serial.wrapping_sub(1)));
        match kind {
            0 => data.extend(word(0)),
            1 => {
                let theme = b"Vendor-HighContrastInverse";
                data.extend(word(theme.len() as u32));
                data.extend(theme);
                data.resize(data.len().next_multiple_of(4), 0);
            }
            _ => data.extend([0xff; 8]),
        }
    }
    data
}

#[test]
fn complete_snapshots_in_both_orders_even_across_serial_wrap() {
    for little in [true, false] {
        for serial in [0, 0x12345678, u32::MAX] {
            let mut bytes = property(little, serial);
            assert_eq!(
                xsettings(&bytes),
                Some(Settings {
                    reduced_motion: Some(true),
                    high_contrast: Some(true)
                })
            );
            for cut in 0..bytes.len() {
                assert_eq!(xsettings(&bytes[..cut]), None, "cut at {cut}");
            }
            bytes[if little { 40 } else { 43 }] = 1;
            assert_eq!(xsettings(&bytes).unwrap().reduced_motion, Some(false));
        }
    }
}

#[test]
fn invalid_lengths_types_and_trailing_bytes_reject_even_valid_prefixes() {
    let original = property(true, 7);
    for (start, n) in [(0, 1), (8, 4), (12, 1), (14, 2), (original.len() - 32, 4)] {
        let mut bytes = original.clone();
        bytes[start..start + n].fill(0xff);
        assert_eq!(xsettings(&bytes), None, "offset {start}");
    }
    let mut bytes = original;
    bytes[8] = 2;
    assert_eq!(xsettings(&bytes), None);
    bytes[8] = 3;
    bytes.push(0);
    assert_eq!(xsettings(&bytes), None);
    // A well-formed string which would otherwise pass the decoder.
    bytes.truncate(bytes.len() - 33);
    bytes.extend((MAX_BYTES as u32).to_le_bytes());
    bytes.resize(bytes.len() + MAX_BYTES, b'x');
    assert_eq!(xsettings(&bytes), None);
}

#[test]
fn ini_sections_booleans_themes_and_kde_factor() {
    for name in [
        "HighContrast",
        "HighContrastInverse",
        "CustomHighContrast",
        "Custom-HighContrastInverse",
    ] {
        let text = format!("[Settings]\r\n gtk-theme-name = {name} \r\n#gtk-theme-name=Light");
        assert_eq!(gtk(text.as_bytes()).high_contrast, Some(true));
    }
    for (value, expected) in [
        ("0", Some(true)),
        ("False", Some(true)),
        ("1", Some(false)),
        ("true", Some(false)),
        ("?", None),
    ] {
        let text = format!(
            "[Settings]\ngtk-theme-name=HighContrast-Dark\ngtk-enable-animations = {value}\n[Other]\ngtk-enable-animations=0"
        );
        assert_eq!(
            gtk(text.as_bytes()),
            Settings {
                high_contrast: Some(false),
                reduced_motion: expected
            }
        );
    }
    for (value, expected) in [
        ("0", Some(true)),
        ("0.00", Some(true)),
        ("0.01", Some(false)),
        ("NaN", None),
        ("-1", None),
        ("", None),
    ] {
        let text = format!(
            "[General]\nAnimationDurationFactor=0\n[KDE]\nAnimationDurationFactor = {value}"
        );
        assert_eq!(kde_reduced_motion(text.as_bytes()), expected);
    }
}

#[test]
fn missing_broken_and_huge_files_are_ignored() {
    for tail in [vec![0], vec![0xff], vec![b' '; MAX_BYTES]] {
        let mut bytes =
            b"[Settings]\ngtk-theme-name=HighContrast\n[KDE]\nAnimationDurationFactor=0\n".to_vec();
        bytes.extend(tail);
        assert_eq!(gtk(&bytes), Settings::default());
        assert_eq!(kde_reduced_motion(&bytes), None);
    }
    for bytes in [
        b"".as_slice(),
        b"[Settings\ngtk-enable-animations=0",
        b"[Settings]\ngtk-theme-name=",
        b"[KDE]\nAnimationDurationFact",
    ] {
        assert_eq!(gtk(bytes), Settings::default());
        assert_eq!(kde_reduced_motion(bytes), None);
    }
}
