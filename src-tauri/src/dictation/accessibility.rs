//! Accessibility trust checks for Voice Typing.
//!
//! [`is_trusted_no_prompt`] only reads the current trust state and never shows a system prompt.
//! [`request_trust_prompt`] is called solely by the explicit `request_accessibility_permission`
//! command when the user opts in from Settings.

use std::ffi::c_void;

use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType};

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> u8;
    /// `CFStringRef` global naming the prompt option in the options dictionary.
    static kAXTrustedCheckOptionPrompt: *const c_void;
}

/// Whether this process already has Accessibility access, without prompting.
pub fn is_trusted_no_prompt() -> bool {
    // SAFETY: `AXIsProcessTrusted` takes no arguments and has no preconditions.
    unsafe { AXIsProcessTrusted() != 0 }
}

/// Asks macOS to show the Accessibility prompt. Only called from the explicit Settings command.
pub fn request_trust_prompt() -> bool {
    // SAFETY: `kAXTrustedCheckOptionPrompt` is an exported immutable CFStringRef global from
    // ApplicationServices.framework, valid for the lifetime of the process.
    let prompt_key: &CFString = unsafe { &*kAXTrustedCheckOptionPrompt.cast::<CFString>() };
    let prompt_value = CFBoolean::new(true);
    let options =
        CFDictionary::<CFString, CFType>::from_slices(&[prompt_key], &[prompt_value.as_ref()]);
    let options_ptr = CFRetained::as_ptr(&options).as_ptr().cast::<c_void>();
    // SAFETY: `options` is a valid one-entry CFDictionary alive across the call and matches
    // `AXIsProcessTrustedWithOptions`'s CFDictionaryRef parameter.
    unsafe { AXIsProcessTrustedWithOptions(options_ptr) != 0 }
}
