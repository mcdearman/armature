//! What Android needs of the activity the app runs in: its clipboard, the
//! part of its window that is not under the status bar or the keyboard,
//! and the soft keyboard itself.
//!
//! The Java side is reached through JNI, with the virtual machine that
//! `android-activity` records in `ndk-context` as the app starts, and the
//! activity it holds.

use jni::JNIEnv;
use jni::objects::{JObject, JString, JValue};

use winit::platform::android::activity::AndroidApp;

/// The activity the app was started in, once [`run_in`](crate::run_in) is
/// given it: the latest, should the system start the library again.
static ACTIVITY: std::sync::Mutex<Option<AndroidApp>> = std::sync::Mutex::new(None);

pub(crate) fn started_in(activity: AndroidApp) {
    *ACTIVITY.lock().unwrap_or_else(|e| e.into_inner()) = Some(activity);
}

pub(crate) fn activity() -> Option<AndroidApp> {
    ACTIVITY.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Shows the soft keyboard, or puts it away.
pub(crate) fn show_keyboard(show: bool) {
    let Some(activity) = activity() else { return };
    // Explicitly: an implicit request is one the keyboard may ignore.
    if show { activity.show_soft_input(false) } else { activity.hide_soft_input(false) }
}

/// Runs `f` with the JNI environment of this thread and the activity.
fn with_activity<T>(f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<T>) -> Result<T, String> {
    let context = ndk_context::android_context();
    if context.vm().is_null() || context.context().is_null() {
        return Err("no Android activity is known".into());
    }
    // SAFETY: android-activity records the process's virtual machine and a
    // global reference to the activity, both of which outlive the app.
    let vm = unsafe { jni::JavaVM::from_raw(context.vm().cast()) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread_permanently().map_err(|e| e.to_string())?;
    // The activity itself, which android-activity holds; ndk-context's
    // context is the application, which has no window.
    let raw = activity().map(|a| a.activity_as_ptr()).filter(|p| !p.is_null()).unwrap_or(context.context());
    // SAFETY: as above; the reference is global, and wrapping it does not take it over.
    let activity = unsafe { JObject::from_raw(raw.cast()) };
    let result = env.with_local_frame(16, |env| f(env, &activity));
    // A Java exception left pending would make every later call fail.
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    result.map_err(|e| e.to_string())
}

fn clipboard_manager<'a>(env: &mut JNIEnv<'a>, activity: &JObject) -> jni::errors::Result<JObject<'a>> {
    let name = env.new_string("clipboard")?;
    env.call_method(activity, "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", &[JValue::Object(&name)])?.l()
}

/// The text on the system clipboard, if it holds any.
pub(crate) fn clipboard_text() -> Result<Option<String>, String> {
    with_activity(|env, activity| {
        let manager = clipboard_manager(env, activity)?;
        if manager.is_null() {
            return Ok(None);
        }
        let clip = env.call_method(&manager, "getPrimaryClip", "()Landroid/content/ClipData;", &[])?.l()?;
        if clip.is_null() || env.call_method(&clip, "getItemCount", "()I", &[])?.i()? == 0 {
            return Ok(None);
        }
        let item = env.call_method(&clip, "getItemAt", "(I)Landroid/content/ClipData$Item;", &[JValue::Int(0)])?.l()?;
        // Whatever the clip holds, as text: a link, an intent or styled text too.
        let text = env.call_method(&item, "coerceToText", "(Landroid/content/Context;)Ljava/lang/CharSequence;", &[JValue::Object(activity)])?.l()?;
        if text.is_null() {
            return Ok(None);
        }
        let text = JString::from(env.call_method(&text, "toString", "()Ljava/lang/String;", &[])?.l()?);
        Ok(Some(env.get_string(&text)?.into()))
    })
}

/// Puts `text` on the system clipboard.
pub(crate) fn set_clipboard_text(text: &str) -> Result<(), String> {
    with_activity(|env, activity| {
        let manager = clipboard_manager(env, activity)?;
        if manager.is_null() {
            return Ok(());
        }
        let label = env.new_string("text")?;
        let text = env.new_string(text)?;
        let clip = env
            .call_static_method(
                "android/content/ClipData",
                "newPlainText",
                "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/ClipData;",
                &[JValue::Object(&label), JValue::Object(&text)],
            )?
            .l()?;
        env.call_method(&manager, "setPrimaryClip", "(Landroid/content/ClipData;)V", &[JValue::Object(&clip)])?;
        Ok(())
    })
}

/// The part of the window that can be seen, in physical pixels from the
/// window's top left: left, top, right, bottom. What the status bar, the
/// navigation bar and the soft keyboard cover is outside it.
///
/// A native activity's window is not resized for the keyboard, and winit
/// does not pass on the change of its content's rectangle, so this is
/// asked of the window's decor view, which knows what covers it.
pub(crate) fn visible_frame() -> Result<(i32, i32, i32, i32), String> {
    with_activity(|env, activity| {
        let window = env.call_method(activity, "getWindow", "()Landroid/view/Window;", &[])?.l()?;
        let decor = env.call_method(&window, "getDecorView", "()Landroid/view/View;", &[])?.l()?;
        let rect = env.new_object("android/graphics/Rect", "()V", &[])?;
        // On the screen, not the window.
        env.call_method(&decor, "getWindowVisibleDisplayFrame", "(Landroid/graphics/Rect;)V", &[JValue::Object(&rect)])?;
        let mut side = |name: &str| env.get_field(&rect, name, "I").and_then(|v| v.i());
        let (l, t, r, b) = (side("left")?, side("top")?, side("right")?, side("bottom")?);
        let at = env.new_int_array(2)?;
        env.call_method(&decor, "getLocationOnScreen", "([I)V", &[JValue::Object(&at)])?;
        let mut xy = [0i32; 2];
        env.get_int_array_region(&at, 0, &mut xy)?;
        Ok((l - xy[0], t - xy[1], r - xy[0], b - xy[1]))
    })
}
