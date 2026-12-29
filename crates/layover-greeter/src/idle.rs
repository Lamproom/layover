//! Output darkening / black-gamma helper for `layover-greeter` using standard
//! `zwlr_gamma_control_manager_v1` and `zwlr_output_power_manager_v1`.
//! Matches `layover`'s `dark_with = "black"` mode so Samsung G9 + KVM HPD links
//! never drop in greeter idle.

use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::os::unix::fs::FileExt;
use wayland_client::protocol::wl_output;
use wayland_client::{Connection, Proxy, QueueHandle};
use wayland_protocols_wlr::gamma_control::v1::client::{
    zwlr_gamma_control_manager_v1, zwlr_gamma_control_v1,
};
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1, zwlr_output_power_v1,
};

pub struct ScreenDark<S> {
    pub gamma_mgr: Option<zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1>,
    pub power_mgr: Option<zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1>,
    pub gamma_controls: BTreeMap<u32, zwlr_gamma_control_v1::ZwlrGammaControlV1>,
    pub gamma_sizes: BTreeMap<u32, u32>,
    pub gamma_refused: BTreeSet<u32>,
    pub power_controls: Vec<zwlr_output_power_v1::ZwlrOutputPowerV1>,
    pub black: bool,
    pub standby: bool,
    _marker: std::marker::PhantomData<S>,
}

impl<S> Default for ScreenDark<S> {
    fn default() -> Self {
        Self {
            gamma_mgr: None,
            power_mgr: None,
            gamma_controls: BTreeMap::new(),
            gamma_sizes: BTreeMap::new(),
            gamma_refused: BTreeSet::new(),
            power_controls: Vec::new(),
            black: false,
            standby: false,
            _marker: std::marker::PhantomData,
        }
    }
}

impl<S: 'static> ScreenDark<S> {
    pub fn set_black(
        &mut self,
        on: bool,
        outputs: &[(u32, wl_output::WlOutput)],
        qh: &QueueHandle<S>,
        conn: &Connection,
    ) -> bool
    where
        S: wayland_client::Dispatch<zwlr_gamma_control_v1::ZwlrGammaControlV1, u32>,
    {
        let Some(mgr) = &self.gamma_mgr else { return false };
        if !on {
            self.black = false;
            for (_, c) in std::mem::take(&mut self.gamma_controls) {
                c.destroy();
            }
            self.gamma_sizes.clear();
            let _ = conn.flush();
            return true;
        }
        let mut live = 0usize;
        for (id, out) in outputs {
            if !out.is_alive() {
                continue;
            }
            live += 1;
            if self.gamma_refused.contains(id) {
                self.black = false;
                return false;
            }
        }
        if live == 0 {
            self.black = false;
            return false;
        }
        self.black = true;
        for (id, out) in outputs {
            if !out.is_alive() {
                continue;
            }
            let ctrl = self
                .gamma_controls
                .entry(*id)
                .or_insert_with(|| mgr.get_gamma_control(out, qh, *id));
            if let Some(&size) = self.gamma_sizes.get(id)
                && let Some(fd) = ramp_fd(&layover_core::warm::ramp(size as usize, [0.0; 3]))
            {
                ctrl.set_gamma(fd.as_fd());
            }
        }
        let _ = conn.flush();
        true
    }

    pub fn set_standby(
        &mut self,
        off: bool,
        outputs: &[(u32, wl_output::WlOutput)],
        qh: &QueueHandle<S>,
        conn: &Connection,
    ) -> bool
    where
        S: wayland_client::Dispatch<zwlr_output_power_v1::ZwlrOutputPowerV1, u32>,
    {
        let Some(mgr) = &self.power_mgr else { return false };
        self.standby = off;
        let mode =
            if off { zwlr_output_power_v1::Mode::Off } else { zwlr_output_power_v1::Mode::On };
        for c in self.power_controls.drain(..) {
            c.destroy();
        }
        for (id, out) in outputs {
            if !out.is_alive() {
                continue;
            }
            let c = mgr.get_output_power(out, qh, *id);
            c.set_mode(mode);
            self.power_controls.push(c);
        }
        let _ = conn.flush();
        true
    }

    pub fn apply_gamma_size(&mut self, id: u32, size: u32, conn: &Connection) {
        self.gamma_sizes.insert(id, size);
        if self.black
            && let Some(ctrl) = self.gamma_controls.get(&id)
            && let Some(fd) = ramp_fd(&layover_core::warm::ramp(size as usize, [0.0; 3]))
        {
            ctrl.set_gamma(fd.as_fd());
            let _ = conn.flush();
        }
    }
}

fn ramp_fd(ramp: &[u16]) -> Option<OwnedFd> {
    // SAFETY: memfd_create returns a new owned fd or -1.
    let raw = unsafe { libc::memfd_create(c"layover-greeter-gamma".as_ptr(), libc::MFD_CLOEXEC) };
    if raw < 0 {
        return None;
    }
    // SAFETY: valid owned fd returned above.
    let file = unsafe { std::fs::File::from_raw_fd(raw) };
    let bytes: Vec<u8> = ramp.iter().flat_map(|v| v.to_ne_bytes()).collect();
    file.set_len(bytes.len() as u64).ok()?;
    file.write_all_at(&bytes, 0).ok()?;
    Some(OwnedFd::from(file))
}
