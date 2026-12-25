//! The global shortcut presets. Letter keys only: Carbon `RegisterEventHotKey` needs no
//! permission, while a media key would need an event tap and Accessibility.

use global_hotkey::hotkey::{Code, HotKey, Modifiers};

use crate::contracts::{AppError, HotkeyPreset, VoiceTypingHotkey};

/// The only key any preset uses.
const KEY: Code = Code::KeyR;
/// The only key any Voice Typing preset uses. Letter keys need no Accessibility permission.
const VOICE_TYPING_KEY: Code = Code::KeyD;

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

pub fn voice_typing_modifiers(preset: VoiceTypingHotkey) -> Modifiers {
    match preset {
        VoiceTypingHotkey::CtrlOptionD => Modifiers::CONTROL | Modifiers::ALT,
        VoiceTypingHotkey::CtrlOptionCmdD => Modifiers::CONTROL | Modifiers::ALT | Modifiers::META,
        VoiceTypingHotkey::OptionShiftCmdD => Modifiers::ALT | Modifiers::SHIFT | Modifiers::META,
    }
}

pub fn voice_typing_hotkey(preset: VoiceTypingHotkey) -> HotKey {
    HotKey::new(Some(voice_typing_modifiers(preset)), VOICE_TYPING_KEY)
}

/// As macOS menus write it.
pub fn voice_typing_symbols(preset: VoiceTypingHotkey) -> &'static str {
    match preset {
        VoiceTypingHotkey::CtrlOptionD => "⌃⌥D",
        VoiceTypingHotkey::CtrlOptionCmdD => "⌃⌥⌘D",
        VoiceTypingHotkey::OptionShiftCmdD => "⌥⇧⌘D",
    }
}

/// What the user sees when a Voice Typing shortcut cannot be registered.
pub fn voice_typing_register_error(
    preset: VoiceTypingHotkey,
    error: &global_hotkey::Error,
) -> AppError {
    let symbols = voice_typing_symbols(preset);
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

    const ALL_VOICE_TYPING: [VoiceTypingHotkey; 3] = [
        VoiceTypingHotkey::CtrlOptionD,
        VoiceTypingHotkey::CtrlOptionCmdD,
        VoiceTypingHotkey::OptionShiftCmdD,
    ];

    #[test]
    fn every_voice_typing_preset_is_d_with_exactly_its_modifiers() {
        let expected = [
            (
                VoiceTypingHotkey::CtrlOptionD,
                Modifiers::CONTROL | Modifiers::ALT,
            ),
            (
                VoiceTypingHotkey::CtrlOptionCmdD,
                Modifiers::CONTROL | Modifiers::ALT | Modifiers::META,
            ),
            (
                VoiceTypingHotkey::OptionShiftCmdD,
                Modifiers::ALT | Modifiers::SHIFT | Modifiers::META,
            ),
        ];
        for (preset, mods) in expected {
            let key = voice_typing_hotkey(preset);
            assert_eq!(key.key, Code::KeyD, "{preset:?}");
            assert_eq!(key.mods, mods, "{preset:?}");
            assert!(!key.repeat, "{preset:?} must not repeat");
        }
        assert_ne!(Code::KeyD, Code::KeyR);
        assert_eq!(voice_typing_symbols(VoiceTypingHotkey::CtrlOptionD), "⌃⌥D");
        assert_eq!(
            voice_typing_symbols(VoiceTypingHotkey::CtrlOptionCmdD),
            "⌃⌥⌘D"
        );
        assert_eq!(
            voice_typing_symbols(VoiceTypingHotkey::OptionShiftCmdD),
            "⌥⇧⌘D"
        );
    }

    #[test]
    fn voice_typing_presets_never_reach_a_media_key_or_collide_with_recording() {
        let media = [
            Code::MediaPlayPause,
            Code::MediaStop,
            Code::MediaTrackNext,
            Code::MediaTrackPrevious,
            Code::AudioVolumeUp,
            Code::AudioVolumeDown,
            Code::AudioVolumeMute,
        ];
        let ids: std::collections::HashSet<u32> = ALL
            .iter()
            .map(|preset| hotkey(*preset).id())
            .chain(
                ALL_VOICE_TYPING
                    .iter()
                    .map(|preset| voice_typing_hotkey(*preset).id()),
            )
            .collect();
        assert_eq!(ids.len(), ALL.len() + ALL_VOICE_TYPING.len());
        for preset in ALL_VOICE_TYPING {
            let key = voice_typing_hotkey(preset);
            assert!(!media.contains(&key.key), "{preset:?}");
            assert_ne!(key.key, Code::KeyR, "{preset:?}");
        }
    }

    #[test]
    fn voice_typing_refusal_names_the_preset_symbols() {
        let error = voice_typing_register_error(
            VoiceTypingHotkey::CtrlOptionD,
            &global_hotkey::Error::AlreadyRegistered(voice_typing_hotkey(
                VoiceTypingHotkey::CtrlOptionD,
            )),
        );
        assert!(matches!(
            error,
            AppError::InvalidInput(ref message)
                if message == "⌃⌥D is already used by another app. Choose another shortcut."
        ));
        let error = voice_typing_register_error(
            VoiceTypingHotkey::OptionShiftCmdD,
            &global_hotkey::Error::FailedToRegister("OSStatus -9878".into()),
        );
        assert!(matches!(
            error,
            AppError::InvalidInput(ref message) if message.starts_with("⌥⇧⌘D is already used")
        ));
    }
}
