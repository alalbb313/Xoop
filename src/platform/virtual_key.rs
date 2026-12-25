//! Stable key identifiers used in desktop tool preferences.
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

pub(crate) fn virtual_key(name: &str) -> Option<VIRTUAL_KEY> {
    Some(match name {
        "left-command" => VK_LWIN,
        "right-command" => VK_RWIN,
        "left-alt" => VK_LMENU,
        "left-control" => VK_LCONTROL,
        "left-shift" => VK_LSHIFT,
        "right-alt" => VK_RMENU,
        "right-control" => VK_RCONTROL,
        "right-shift" => VK_RSHIFT,
        "middle-mouse" => VK_MBUTTON,
        "up" => VK_UP,
        "down" => VK_DOWN,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "space" => VK_SPACE,
        "escape" => VK_ESCAPE,
        "enter" => VK_RETURN,
        "backspace" => VK_BACK,
        "tab" => VK_TAB,
        "home" => VK_HOME,
        "end" => VK_END,
        "delete" => VK_DELETE,
        "insert" => VK_INSERT,
        "pageup" => VK_PRIOR,
        "pagedown" => VK_NEXT,
        "printscreen" => VK_SNAPSHOT,
        "scrolllock" => VK_SCROLL,
        "pause" => VK_PAUSE,
        "numpad-add" => VK_ADD,
        "numpad-subtract" => VK_SUBTRACT,
        "numpad-divide" => VK_DIVIDE,
        "numpad-multiply" => VK_MULTIPLY,
        "numpad-clear" => VK_CLEAR,
        "numpad-decimal" => VK_DECIMAL,
        "numpad-equal" => VK_OEM_NEC_EQUAL,
        "`" => VK_OEM_3,
        "-" => VK_OEM_MINUS,
        "=" => VK_OEM_PLUS,
        "[" => VK_OEM_4,
        "]" => VK_OEM_6,
        "\\" => VK_OEM_5,
        ";" => VK_OEM_1,
        "'" => VK_OEM_7,
        "," => VK_OEM_COMMA,
        "." => VK_OEM_PERIOD,
        "/" => VK_OEM_2,
        n if n.starts_with('f')
            && matches!(
                n.as_bytes(),
                [_, b'1'..=b'9'] | [_, b'1'..=b'2', b'0'..=b'9']
            ) =>
        {
            VK_F1
                + (n[1..]
                    .parse::<u16>()
                    .ok()
                    .filter(|v| (1..=24).contains(v))?
                    - 1)
        }
        n if n.len() == 8 && n.starts_with("numpad-") => {
            VK_NUMPAD0 + n[7..].parse::<u16>().ok().filter(|v| *v <= 9)?
        }
        _ => match name.as_bytes() {
            [c] if c.is_ascii_alphanumeric() => c.to_ascii_uppercase().into(),
            _ => return None,
        },
    })
}
