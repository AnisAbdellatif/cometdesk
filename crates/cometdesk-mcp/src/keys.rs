//! Key names the device accepts (W3C `KeyboardEvent.code`), same set as
//! `cometdesk_view::keymap::code_name`. The device ignores unknown names silently, so callers
//! check here first. Entry point: `lookup`.

const NAMES: &str = "\
KeyA KeyB KeyC KeyD KeyE KeyF KeyG KeyH KeyI KeyJ KeyK KeyL KeyM KeyN KeyO KeyP KeyQ KeyR KeyS \
KeyT KeyU KeyV KeyW KeyX KeyY KeyZ Digit0 Digit1 Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 \
Digit8 Digit9 Enter Escape Backspace Tab Space Minus Equal BracketLeft BracketRight Backslash \
Semicolon Quote Backquote Comma Period Slash CapsLock F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12 F20 \
PrintScreen ScrollLock Pause Insert Home PageUp Delete End PageDown ArrowRight ArrowLeft \
ArrowDown ArrowUp ControlLeft ShiftLeft AltLeft MetaLeft ControlRight ShiftRight AltRight \
MetaRight ContextMenu NumLock NumpadDivide NumpadMultiply NumpadSubtract NumpadAdd NumpadEnter \
NumpadDecimal Numpad0 Numpad1 Numpad2 Numpad3 Numpad4 Numpad5 Numpad6 Numpad7 Numpad8 Numpad9 \
Power IntlBackslash IntlYen IntlRo KanaMode Convert NonConvert AudioVolumeMute AudioVolumeUp \
AudioVolumeDown";

pub fn lookup(name: &str) -> Option<&'static str> {
    NAMES.split(' ').find(|n| *n == name)
}
