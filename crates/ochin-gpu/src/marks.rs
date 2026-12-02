//! Named GPU events around the copies we record (`OCHIN_COPY_MARKS=1`, a
//! diagnostic, off by default).
//!
//! A GPU trace (Nsight Graphics, PIX) lists every copy of a frame but not who
//! asked for it: the title's own copies and the ones we make to keep memory
//! in step look alike there. With the switch on, each copy we record sits in
//! an event named after its source, so a trace's markers sum the copies' card
//! time by source. The names are plain PIX events (metadata 0, UTF-16 text).
//! Off, [`copy`] returns at its first line and records nothing.

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;
use windows::core::Interface;

/// `OCHIN_COPY_MARKS=1`, read once.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OCHIN_COPY_MARKS").is_some_and(|v| v == "1"))
}

/// An open event on a command list, ended when dropped.
pub(crate) struct Mark(Option<ID3D12GraphicsCommandList>);

/// Opens an event named `what` on `list` (nothing with the switch off) until
/// the result is dropped: hold it over the copy it names, on the same list.
pub(crate) fn copy(list: &impl Interface, what: &'static str) -> Mark {
    if !on() {
        return Mark(None);
    }
    let Ok(list) = list.cast::<ID3D12GraphicsCommandList>() else {
        return Mark(None);
    };
    let text = event_text(what);
    // SAFETY: an open list; the text is copied when recorded.
    unsafe { list.BeginEvent(0, Some(text.as_ptr().cast()), 2 * text.len() as u32) };
    Mark(Some(list))
}

/// An event's name as PIX takes it: UTF-16 with its terminating zero.
fn event_text(what: &str) -> Vec<u16> {
    what.encode_utf16().chain([0]).collect()
}

impl Drop for Mark {
    fn drop(&mut self) {
        if let Some(list) = &self.0 {
            // SAFETY: the list the event was opened on, still open.
            unsafe { list.EndEvent() };
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_end_in_a_zero() {
        assert_eq!(super::event_text("ab"), vec![u16::from(b'a'), u16::from(b'b'), 0]);
        assert_eq!(super::event_text(""), vec![0]);
    }
}
