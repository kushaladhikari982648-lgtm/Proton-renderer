//! Android NativeActivity smoke test for the experimental Proton world path.
//! Not a Minecraft launcher or renderer integration.
#[cfg(any(target_os = "android", feature = "check-android"))]
mod android;
