//! `OCHIN_ROOT_ARG_SKIP=1`: a draw's graphics root arguments that the host
//! list already holds are not set again. Off by default.
//!
//! Every draw and mesh dispatch of the title sets all of its pipeline's root
//! arguments on the host list ([`crate::draw::State::bind`]): the user-data
//! constants (up to 64 dwords) and each root view, whether or not they
//! changed since the draw before (a G-buffer pass: some 2,250 draws of one
//! pixel program a frame, in runs of a few dozen per pipeline). D3D12 keeps
//! root arguments across draws and across `SetPipelineState`; only
//! `SetGraphicsRootSignature` (and a new recording) leaves them undefined. So
//! an argument set again to the value it holds changes nothing the card
//! does, and leaving the call out is exact.
//!
//! What the host list holds is tracked per [`crate::draw::State`], keyed by
//! root parameter, and forgotten ([`RootArgs::clear`]) wherever that state's
//! own tracking of the root signature is: at every `SetGraphicsRootSignature`
//! it records (which follows every new recording, heap change, mesh rest and
//! `State::replay` after a pass of ours), and around indirect executions.
//! Every graphics root argument `bind` sets goes through here, so a
//! parameter one program uses for a root view of ours and another for the
//! title's is still known by the value set last. Compute arguments are not
//! filtered (the layer's own compute passes share those lists).
//!
//! A line every 600 frames counts the calls asked for and left out.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether the switch is on (read once).
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("OCHIN_ROOT_ARG_SKIP");
        if on {
            tracing::info!("OCHIN_ROOT_ARG_SKIP=1: graphics root arguments the host list already holds are not set again");
        }
        on
    })
}

/// The kind of a root argument (a parameter's type is fixed by its root
/// signature; kept with the value all the same).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Cbv,
    Srv,
    Uav,
    Table,
}

/// What one host list holds of the graphics root arguments set through
/// here since its root signature was last set.
#[derive(Default)]
pub(crate) struct RootArgs {
    /// Root constants by parameter: the dwords set from offset 0.
    constants: Vec<(u32, Vec<u32>)>,
    /// Root views and one-view tables by parameter: kind and GPU address
    /// (or descriptor handle).
    views: Vec<(u32, Kind, u64)>,
}

impl RootArgs {
    /// Nothing is known any more (a root signature was set, or something
    /// else may have set arguments).
    pub(crate) fn clear(&mut self) {
        self.constants.clear();
        self.views.clear();
    }

    /// Whether `values` must be set at `param` (from offset 0); noted as
    /// held if so.
    pub(crate) fn constants(&mut self, param: u32, values: &[u32]) -> bool {
        count(CONSTANTS_ASKED);
        match self.constants.iter_mut().find(|(p, _)| *p == param) {
            Some((_, held)) if held.as_slice() == values => {
                count(CONSTANTS_LEFT_OUT);
                false
            }
            Some((_, held)) => {
                held.clear();
                held.extend_from_slice(values);
                true
            }
            None => {
                self.constants.push((param, values.to_vec()));
                true
            }
        }
    }

    /// Whether the view or table `value` of `kind` must be set at `param`;
    /// noted as held if so.
    pub(crate) fn view(&mut self, param: u32, kind: Kind, value: u64) -> bool {
        count(VIEWS_ASKED);
        match self.views.iter_mut().find(|(p, ..)| *p == param) {
            Some((_, k, v)) if *k == kind && *v == value => {
                count(VIEWS_LEFT_OUT);
                false
            }
            Some(entry) => {
                *entry = (param, kind, value);
                true
            }
            None => {
                self.views.push((param, kind, value));
                true
            }
        }
    }
}

const CONSTANTS_ASKED: usize = 0;
const CONSTANTS_LEFT_OUT: usize = 1;
const VIEWS_ASKED: usize = 2;
const VIEWS_LEFT_OUT: usize = 3;
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn count(which: usize) {
    COUNTS[which].fetch_add(1, Relaxed);
}

/// The 600-frame line: called at each graphics bind with the switch on.
pub(crate) fn report() {
    static FROM: AtomicU64 = AtomicU64::new(u64::MAX);
    let frame = crate::frame::current();
    let from = FROM.load(Relaxed);
    if from == u64::MAX {
        let _ = FROM.compare_exchange(u64::MAX, frame, Relaxed, Relaxed);
        return;
    }
    if frame < from + 600 || FROM.compare_exchange(from, frame, Relaxed, Relaxed).is_err() {
        return;
    }
    let frames = (frame - from) as f64;
    let [ca, cl, va, vl] = COUNTS.each_ref().map(|c| c.swap(0, Relaxed) as f64 / frames);
    tracing::info!(
        "graphics root arguments a frame over {frames:.0} frames (OCHIN_ROOT_ARG_SKIP): constants set {:.0} of {:.0} asked \
         ({:.0} left out as held), root views and one-view tables set {:.0} of {:.0} ({:.0} left out)",
        ca - cl,
        ca,
        cl,
        va - vl,
        va,
        vl
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_argument_is_set_again_only_when_it_changed() {
        let mut held = RootArgs::default();
        assert!(held.constants(0, &[1, 2, 3, 4]));
        assert!(!held.constants(0, &[1, 2, 3, 4]));
        assert!(held.constants(0, &[1, 2, 3, 5]));
        // A shorter set is another set (the dwords past it keep what they
        // held, but this one is not known to equal the one before).
        assert!(held.constants(0, &[1, 2, 3]));
        assert!(!held.constants(0, &[1, 2, 3]));
        // Another parameter has its own.
        assert!(held.constants(1, &[1, 2, 3]));
        assert!(held.view(2, Kind::Cbv, 0x1000));
        assert!(!held.view(2, Kind::Cbv, 0x1000));
        assert!(held.view(2, Kind::Cbv, 0x1100));
        assert!(held.view(3, Kind::Srv, 0x1100));
        // The same value of another kind at a parameter is set.
        assert!(held.view(3, Kind::Table, 0x1100));
        assert!(!held.view(3, Kind::Table, 0x1100));
    }

    #[test]
    fn nothing_is_held_after_a_root_signature() {
        let mut held = RootArgs::default();
        assert!(held.constants(0, &[7]));
        assert!(held.view(1, Kind::Uav, 9));
        held.clear();
        assert!(held.constants(0, &[7]));
        assert!(held.view(1, Kind::Uav, 9));
    }

    /// A parameter a program uses for one of our views, and another program
    /// of the same root signature for the title's: the value set last is
    /// what is held, whichever set it.
    #[test]
    fn the_value_set_last_is_held_whoever_set_it() {
        let mut held = RootArgs::default();
        assert!(held.view(4, Kind::Srv, 0xA000)); // the title's view
        assert!(held.view(4, Kind::Srv, 0xB000)); // ours, same parameter
        assert!(held.view(4, Kind::Srv, 0xA000)); // the title's again: set
    }
}
