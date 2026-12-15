use std::collections::HashMap;
use std::sync::OnceLock;

/// Windows virtual-key code → display name.
pub fn name(key_code: i32) -> String {
    map()
        .get(&key_code)
        .cloned()
        .unwrap_or_else(|| format!("Key{key_code}"))
}

pub fn is_modifier(key_code: i32) -> bool {
    matches!(
        key_code,
        0xA0 | 0xA1 | // L/R Shift
        0xA2 | 0xA3 | // L/R Ctrl
        0xA4 | 0xA5 | // L/R Alt
        0x5B | 0x5C | // L/R Win
        0x10 | 0x11 | 0x12 | // generic Shift/Ctrl/Alt
        0x14 | // Caps Lock
        0x5D // Apps/Menu
    )
}

/// Build a stable id + display name for a shortcut chord.
/// Modifier order: Ctrl → Alt → Shift → Win (Windows convention).
/// Mask bits: Ctrl=1, Alt=2, Shift=4, Win=8 (aligned with macOS layout intent).
pub fn combo(ctrl: bool, alt: bool, shift: bool, win: bool, key_code: i32) -> Option<(String, String)> {
    if is_modifier(key_code) {
        return None;
    }

    let mut mask = 0;
    let mut parts: Vec<&str> = Vec::new();
    if ctrl {
        mask |= 1;
        parts.push("Ctrl");
    }
    if alt {
        mask |= 2;
        parts.push("Alt");
    }
    if shift {
        mask |= 4;
        parts.push("Shift");
    }
    if win {
        mask |= 8;
        parts.push("Win");
    }

    // Require Ctrl / Alt / Win — Shift alone is normal typing.
    let primary = mask & (1 | 2 | 8);
    if primary == 0 {
        return None;
    }

    let id = format!("{mask}-{key_code}");
    let display = format!("{}+{}", parts.join("+"), name(key_code));
    Some((id, display))
}

fn map() -> &'static HashMap<i32, String> {
    static MAP: OnceLock<HashMap<i32, String>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut m = HashMap::new();
        let pairs: &[(i32, &str)] = &[
            (0x41, "A"),
            (0x42, "B"),
            (0x43, "C"),
            (0x44, "D"),
            (0x45, "E"),
            (0x46, "F"),
            (0x47, "G"),
            (0x48, "H"),
            (0x49, "I"),
            (0x4A, "J"),
            (0x4B, "K"),
            (0x4C, "L"),
            (0x4D, "M"),
            (0x4E, "N"),
            (0x4F, "O"),
            (0x50, "P"),
            (0x51, "Q"),
            (0x52, "R"),
            (0x53, "S"),
            (0x54, "T"),
            (0x55, "U"),
            (0x56, "V"),
            (0x57, "W"),
            (0x58, "X"),
            (0x59, "Y"),
            (0x5A, "Z"),
            (0x30, "0"),
            (0x31, "1"),
            (0x32, "2"),
            (0x33, "3"),
            (0x34, "4"),
            (0x35, "5"),
            (0x36, "6"),
            (0x37, "7"),
            (0x38, "8"),
            (0x39, "9"),
            (0x20, "Space"),
            (0x0D, "Enter"),
            (0x09, "Tab"),
            (0x08, "Backspace"),
            (0x1B, "Escape"),
            (0x2E, "Delete"),
            (0x2D, "Insert"),
            (0x24, "Home"),
            (0x23, "End"),
            (0x21, "PgUp"),
            (0x22, "PgDn"),
            (0x25, "←"),
            (0x26, "↑"),
            (0x27, "→"),
            (0x28, "↓"),
            (0x70, "F1"),
            (0x71, "F2"),
            (0x72, "F3"),
            (0x73, "F4"),
            (0x74, "F5"),
            (0x75, "F6"),
            (0x76, "F7"),
            (0x77, "F8"),
            (0x78, "F9"),
            (0x79, "F10"),
            (0x7A, "F11"),
            (0x7B, "F12"),
            (0x10, "Shift"),
            (0xA0, "⇧"),
            (0xA1, "⇧R"),
            (0x11, "Ctrl"),
            (0xA2, "Ctrl"),
            (0xA3, "CtrlR"),
            (0x12, "Alt"),
            (0xA4, "Alt"),
            (0xA5, "AltR"),
            (0x5B, "Win"),
            (0x5C, "WinR"),
            (0x14, "Caps"),
            (0x90, "NumLock"),
            (0x91, "ScrollLock"),
            (0xBA, ";"),
            (0xBB, "="),
            (0xBC, ","),
            (0xBD, "-"),
            (0xBE, "."),
            (0xBF, "/"),
            (0xC0, "`"),
            (0xDB, "["),
            (0xDC, "\\"),
            (0xDD, "]"),
            (0xDE, "'"),
            (0x60, "Num0"),
            (0x61, "Num1"),
            (0x62, "Num2"),
            (0x63, "Num3"),
            (0x64, "Num4"),
            (0x65, "Num5"),
            (0x66, "Num6"),
            (0x67, "Num7"),
            (0x68, "Num8"),
            (0x69, "Num9"),
            (0x6A, "Num*"),
            (0x6B, "Num+"),
            (0x6C, "NumEnter"),
            (0x6D, "Num-"),
            (0x6E, "Num."),
            (0x6F, "Num/"),
            (0xAD, "Mute"),
            (0xAE, "Vol-"),
            (0xAF, "Vol+"),
        ];
        for (k, v) in pairs {
            m.insert(*k, (*v).to_string());
        }
        m
    })
}
