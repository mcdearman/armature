//! The system clipboard, for text.
//!
//! On the desktops this is `arboard`. On Android it is the activity's
//! `ClipboardManager`, reached through JNI; should that fail (no activity
//! known, a JNI error), text copied in the app can still be pasted in it,
//! from a clipboard of its own.

/// The system clipboard, or the nearest thing to it.
pub(crate) struct Clipboard {
    #[cfg(not(target_os = "android"))]
    system: arboard::Clipboard,
    /// What was last copied, for when the system's clipboard cannot be had.
    #[cfg(target_os = "android")]
    own: Option<String>,
}

impl Clipboard {
    /// The clipboard, if the platform has one.
    pub(crate) fn new() -> Option<Self> {
        #[cfg(not(target_os = "android"))]
        {
            arboard::Clipboard::new().ok().map(|system| Self { system })
        }
        #[cfg(target_os = "android")]
        {
            Some(Self { own: None })
        }
    }

    /// The text on the clipboard, if it holds text.
    pub(crate) fn get_text(&mut self) -> Option<String> {
        #[cfg(not(target_os = "android"))]
        {
            self.system.get_text().ok()
        }
        #[cfg(target_os = "android")]
        {
            match crate::android::clipboard_text() {
                Ok(text) => text,
                Err(e) => {
                    log::warn!("armature: the clipboard could not be read: {e}");
                    self.own.clone()
                }
            }
        }
    }

    /// Puts `text` on the clipboard.
    pub(crate) fn set_text(&mut self, text: String) {
        #[cfg(not(target_os = "android"))]
        {
            let _ = self.system.set_text(text);
        }
        #[cfg(target_os = "android")]
        {
            if let Err(e) = crate::android::set_clipboard_text(&text) {
                log::warn!("armature: the clipboard could not be written: {e}");
            }
            self.own = Some(text);
        }
    }
}
