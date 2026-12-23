//! The global shortcut presets. Letter keys only: Carbon `RegisterEventHotKey` needs no
//! permission, while a media key would need an event tap and Accessibility.

use global_hotkey::hotkey::{Code, HotKey, Modifiers};

use crate::contracts::{AppError, HotkeyPreset};

/// The only key any preset uses.
const KEY: Code = Code::KeyR;

pub fn modifiers(preset: HotkeyPreset) -> Modifiers {
    match preset {
        HotkeyPreset::CtrlOptionR => Modifiers::CONTROL | Modifiers::ALT,
        HotkeyPreset::CtrlOptionCmdR => Modifiers::CONTROL | Modifiers::ALT | Modifiers::META,
        HotkeyPreset::OptionShiftCmdR => Modifiers::ALT | Modifiers::SHIFT | Modifiers::META,
    }
}

pub fn hotkey(preset: HotkeyPreset) -> HotKey {
    HotKey::new(Some(modifiers(preset)), KEY)
}

/// As macOS menus write it.
pub fn symbols(preset: HotkeyPreset) -> &'static str {
    match preset {
        HotkeyPreset::CtrlOptionR => "⌃⌥R",
        HotkeyPreset::CtrlOptionCmdR => "⌃⌥⌘R",
        HotkeyPreset::OptionShiftCmdR => "⌥⇧⌘R",
    }
}

/// What the user sees when a shortcut cannot be registered.
pub fn register_error(preset: HotkeyPreset, error: &global_hotkey::Error) -> AppError {
    let symbols = symbols(preset);
    match error {
        global_hotkey::Error::AlreadyRegistered(_) | global_hotkey::Error::FailedToRegister(_) => {
            AppError::InvalidInput(format!(
                "{symbols} is already used by another app. Choose another shortcut."
            ))
        }
        other => AppError::InvalidInput(format!("{symbols} could not be set: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [HotkeyPreset; 3] = [
        HotkeyPreset::CtrlOptionR,
        HotkeyPreset::CtrlOptionCmdR,
        HotkeyPreset::OptionShiftCmdR,
    ];

    #[test]
    fn every_preset_is_r_with_exactly_its_modifiers() {
        let expected = [
            (
                HotkeyPreset::CtrlOptionR,
                Modifiers::CONTROL | Modifiers::ALT,
            ),
            (
                HotkeyPreset::CtrlOptionCmdR,
                Modifiers::CONTROL | Modifiers::ALT | Modifiers::META,
            ),
            (
                HotkeyPreset::OptionShiftCmdR,
                Modifiers::ALT | Modifiers::SHIFT | Modifiers::META,
            ),
        ];
        for (preset, mods) in expected {
            let key = hotkey(preset);
            assert_eq!(key.key, Code::KeyR, "{preset:?}");
            assert_eq!(key.mods, mods, "{preset:?}");
            assert!(!key.repeat, "{preset:?} must not repeat");
        }
    }

    #[test]
    fn no_preset_reaches_a_media_key_and_ids_differ() {
        let media = [
            Code::MediaPlayPause,
            Code::MediaStop,
            Code::MediaTrackNext,
            Code::MediaTrackPrevious,
            Code::AudioVolumeUp,
            Code::AudioVolumeDown,
            Code::AudioVolumeMute,
        ];
        let ids: std::collections::HashSet<u32> = ALL.iter().map(|p| hotkey(*p).id()).collect();
        assert_eq!(ids.len(), ALL.len());
        for preset in ALL {
            assert!(!media.contains(&hotkey(preset).key));
        }
    }

    #[test]
    fn refusal_names_the_preset_symbols() {
        let error = register_error(
            HotkeyPreset::CtrlOptionR,
            &global_hotkey::Error::AlreadyRegistered(hotkey(HotkeyPreset::CtrlOptionR)),
        );
        assert!(matches!(
            error,
            AppError::InvalidInput(ref message)
                if message == "⌃⌥R is already used by another app. Choose another shortcut."
        ));
        let error = register_error(
            HotkeyPreset::OptionShiftCmdR,
            &global_hotkey::Error::FailedToRegister("OSStatus -9878".into()),
        );
        assert!(matches!(
            error,
            AppError::InvalidInput(ref message) if message.starts_with("⌥⇧⌘R is already used")
        ));
        assert_eq!(symbols(HotkeyPreset::CtrlOptionCmdR), "⌃⌥⌘R");
    }
}
