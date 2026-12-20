//! One-line device diagnostics for the fixed-function pipeline.
//!
//! A device test is only useful if the log says what the layer actually did. This
//! module assembles the counters the pipeline already keeps into one
//! `key=value` line, and exposes it three ways:
//!
//! * [`proton_state_report`] writes it into a caller's buffer,
//! * [`proton_state_dump`] prints it to stderr, which Android collects under the
//!   `System.err` tag, so `adb logcat` shows it without a host change,
//! * [`proton_state_set_enabled`] switches the whole pipeline at run time, which
//!   is the escape hatch a device test needs when a path misbehaves: the shipped
//!   library can be turned back into a pure forwarder without rebuilding.
//!
//! The report is deliberately flat and stable: it is meant to be grepped from a
//! logcat capture and pasted into a bug report.

use std::ffi::c_char;

use crate::draw_path;

/// Everything the pipeline knows about itself, as one line.
///
/// Fields, in order: draw calls seen, state flushes, client-array binds, the
/// bound program, compiled display lists, list executions, list operations,
/// partial lists, unsupported list draws, immediate-mode begins/batches/vertices/
/// unsubmitted batches, batches this layer drew itself, enabled lights, whether lighting is on,
/// the active fog mode, whether the alpha test can discard, how many
/// desktop-only capabilities were accepted and ignored, and how many calls went
/// to exported desktop GL 1.1 functions GLES cannot express (each such name is
/// also logged once; see [`crate::gl11_entry`]).
pub fn report() -> String {
    let draws = draw_path::stats();
    let lists = crate::list_entry::stats();
    let pipeline = crate::pipeline_entry::snapshot();
    let immediate = crate::immediate_entry::stats();
    format!(
        "proton: draws={} flushes={} arrays={} program={} lists={} list_calls={} list_ops={} list_partial={} list_unsupported={} im_begins={} im_batches={} im_vertices={} im_unsubmitted={} im_uploaded={} lights={} lighting={} fog=0x{:04X} alpha_test={} ignored_caps={} gl11_ignored={} enabled={}",
        draws.draws,
        draws.flushes,
        draws.array_binds,
        draws.program,
        lists.lists,
        lists.calls,
        lists.ops,
        crate::list_entry::partial_lists(),
        crate::list_entry::unsupported_draws(),
        immediate.begins,
        immediate.batches,
        immediate.vertices,
        immediate.unsubmitted,
        immediate.uploaded,
        pipeline.lighting.active_light_count(),
        u8::from(pipeline.lighting.enabled),
        pipeline.fog.mode.to_gl(),
        u8::from(pipeline.alpha_test.active()),
        crate::pipeline_entry::ignored_capabilities(),
        crate::gl11_entry::ignored_calls(),
        u8::from(draw_path::is_enabled()),
    )
}

/// Copy the report into `buffer`, NUL terminated.
///
/// Returns the number of bytes written excluding the NUL, or -1 when the buffer
/// is null, the size is not positive, or the report does not fit. A report is
/// never silently truncated: a partial diagnostics line would be misleading.
///
/// # Safety
/// `buffer` must be valid for writes of `size` bytes, or be null.
#[no_mangle]
pub unsafe extern "system" fn proton_state_report(buffer: *mut c_char, size: i32) -> i32 {
    write_string(&report(), buffer, size)
}

/// Print the report to stderr and return its length.
///
/// On Android, stderr lands in logcat as `System.err`, so a host that calls this
/// once per frame after a marker gets a readable trace without any JNI plumbing.
#[no_mangle]
pub extern "system" fn proton_state_dump() -> u32 {
    let line = report();
    eprintln!("{line}");
    line.len() as u32
}

/// Turn the fixed-function pipeline on or off at run time.
///
/// 0 restores pure forwarding (the library behaves as it did before the pipeline
/// existed); any other value enables state flushing, client-array binding,
/// display lists and fixed-function shading. Returns the previous state.
///
/// Turning it off does not clear state: call `proton_state_reset`,
/// `proton_state_list_reset` and `proton_state_pipeline_reset` for that.
#[no_mangle]
pub extern "system" fn proton_state_set_enabled(enable: i32) -> i32 {
    let previous = draw_path::is_enabled();
    draw_path::set_enabled(enable != 0);
    i32::from(previous)
}

/// Shared, bounds-checked NUL-terminating writer.
pub(crate) unsafe fn write_string(text: &str, buffer: *mut c_char, size: i32) -> i32 {
    if buffer.is_null() || size <= 0 {
        return -1;
    }
    let bytes = text.as_bytes();
    if bytes.len() + 1 > size as usize {
        return -1;
    }
    // SAFETY: the caller guarantees `size` writable bytes and the length check
    // above keeps the write inside them.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr() as *const c_char, buffer, bytes.len());
        *buffer.add(bytes.len()) = 0;
    }
    bytes.len() as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    /// Enables the pipeline for a test and restores the process-wide flags.
    struct Pipeline;

    impl Pipeline {
        fn on() -> Self {
            draw_path::set_enabled(true);
            draw_path::reset();
            crate::list_entry::reset();
            crate::pipeline_entry::reset();
            crate::gl11_entry::reset();
            Self
        }
    }

    impl Drop for Pipeline {
        fn drop(&mut self) {
            draw_path::reset();
            draw_path::set_enabled(false);
            crate::list_entry::reset();
            crate::pipeline_entry::reset();
            crate::gl11_entry::reset();
        }
    }

    #[test]
    fn the_report_names_every_counter() {
        let _pipeline = Pipeline::on();
        let line = report();
        for key in [
            "draws=",
            "flushes=",
            "arrays=",
            "program=",
            "lists=",
            "list_calls=",
            "list_ops=",
            "list_partial=",
            "list_unsupported=",
            "im_begins=",
            "im_batches=",
            "im_vertices=",
            "im_unsubmitted=",
            "im_uploaded=",
            "lights=",
            "lighting=",
            "fog=",
            "alpha_test=",
            "ignored_caps=",
            "gl11_ignored=",
            "enabled=",
        ] {
            assert!(line.contains(key), "the report is missing {key}: {line}");
        }
        assert!(line.starts_with("proton: "), "one greppable prefix: {line}");
        assert!(!line.contains('\n'), "the report is a single line for logcat");
    }

    #[test]
    fn the_report_reflects_live_state() {
        let _pipeline = Pipeline::on();
        assert!(report().contains("lights=1"), "GL_LIGHT0 is on by default");
        assert!(report().contains("enabled=1"));

        // Drive real traffic through the pipeline and check it shows up.
        crate::draw_path::set_array_hook(Some(hook));
        crate::draw_path::set_flush_hook(Some(hook));
        crate::draw_path::set_program(12);
        crate::draw_path::before_draw();
        let name = crate::list_entry::glGenLists(1);
        crate::list_entry::glNewList(name, 0x1300);
        crate::list_entry::record(crate::display_list::ListOp::LoadIdentity);
        crate::list_entry::glEndList();
        crate::list_entry::glCallList(name);

        let line = report();
        assert!(line.contains("draws=1"), "{line}");
        assert!(line.contains("lists=1"), "{line}");
        assert!(line.contains("list_calls=1"), "{line}");
        crate::draw_path::set_array_hook(None);
        crate::draw_path::set_flush_hook(None);
    }

    fn hook(_program: u32) -> i32 {
        0
    }

    #[test]
    fn the_buffer_form_round_trips_and_refuses_a_short_buffer() {
        let _pipeline = Pipeline::on();
        let expected = report();
        let mut buffer = [0 as c_char; 512];
        // SAFETY: the buffer is writable for its full length.
        let written = unsafe { proton_state_report(buffer.as_mut_ptr(), buffer.len() as i32) };
        assert_eq!(written, expected.len() as i32);
        // SAFETY: the function NUL terminated the string inside the buffer.
        let text = unsafe { CStr::from_ptr(buffer.as_ptr()) }.to_str().expect("UTF-8");
        assert_eq!(text, expected);

        // A buffer one byte too small is refused rather than truncated.
        let mut tight = vec![0 as c_char; expected.len()];
        // SAFETY: the vector is writable for its length.
        let refused = unsafe { proton_state_report(tight.as_mut_ptr(), tight.len() as i32) };
        assert_eq!(refused, -1);

        // SAFETY: null and non-positive sizes are rejected before any write.
        assert_eq!(unsafe { proton_state_report(std::ptr::null_mut(), 64) }, -1);
        // SAFETY: as above.
        assert_eq!(unsafe { proton_state_report(buffer.as_mut_ptr(), 0) }, -1);

        // Exactly fitting is accepted: the report plus its NUL.
        let mut exact = vec![0 as c_char; expected.len() + 1];
        // SAFETY: the vector is writable for its length.
        assert_eq!(unsafe { proton_state_report(exact.as_mut_ptr(), exact.len() as i32) }, written);
    }

    #[test]
    fn dumping_prints_one_line_and_reports_its_length() {
        let _pipeline = Pipeline::on();
        let expected = report();
        assert_eq!(proton_state_dump() as usize, expected.len());
    }

    #[test]
    fn the_runtime_switch_turns_the_pipeline_on_and_off() {
        let _pipeline = Pipeline::on();
        assert!(draw_path::is_enabled());
        assert_eq!(proton_state_set_enabled(0), 1, "the previous state is returned");
        assert!(!draw_path::is_enabled());
        assert!(report().contains("enabled=0"));

        // With the pipeline off, capabilities belong to the driver again.
        assert!(!crate::pipeline_entry::set_capability(0x0B50, true));
        assert_eq!(proton_state_set_enabled(1), 0);
        assert!(draw_path::is_enabled());
        assert!(crate::pipeline_entry::set_capability(0x0B50, true));
    }
}
