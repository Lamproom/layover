//! Scoped `logind` power actions and confirmation guard shared between
//! `layover-greeter` and `layover-lock`.

use anyhow::Result;
use layover_core::greeter::SignalRail;
use std::time::{Duration, Instant};

const CONFIRM_WINDOW: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Suspend,
    Reboot,
    UefiFirmware,
    PowerOff,
}

impl PowerAction {
    pub const ALL: [Self; 4] = [Self::Suspend, Self::Reboot, Self::UefiFirmware, Self::PowerOff];

    pub fn label(self) -> &'static str {
        match self {
            Self::Suspend => "Suspend",
            Self::Reboot => "Reboot",
            Self::UefiFirmware => "UEFI Setup",
            Self::PowerOff => "Shut Down",
        }
    }

    pub fn sublabel(self) -> &'static str {
        match self {
            Self::Suspend => "logind",
            Self::Reboot => "reboot",
            Self::UefiFirmware => "firmware",
            Self::PowerOff => "poweroff",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuardOutcome {
    Confirm { action: PowerAction, secs_left: u64, reason: String },
    Proceed(PowerAction),
}

/// Guards destructive power actions against active Switchyard jobs and (when
/// `always_confirm` is set, as on `layover-lock`) accidental clicks while a
/// desktop session is open.
#[derive(Default)]
pub struct PowerGuard {
    pending: Option<(PowerAction, Instant)>,
}

impl PowerGuard {
    pub fn cancel(&mut self) {
        self.pending = None;
    }

    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn pending_status(&mut self, now: Instant) -> Option<(PowerAction, u64)> {
        let (action, until) = self.pending?;
        if now >= until {
            self.pending = None;
            return None;
        }
        let secs = until.saturating_duration_since(now).as_secs().saturating_add(1);
        Some((action, secs))
    }

    pub fn request(
        &mut self,
        action: PowerAction,
        signal: &SignalRail,
        always_confirm: bool,
        now: Instant,
    ) -> GuardOutcome {
        if action == PowerAction::Suspend {
            self.pending = None;
            return GuardOutcome::Proceed(action);
        }
        let needs_guard = always_confirm || signal.has_active_jobs();
        if !needs_guard {
            self.pending = None;
            return GuardOutcome::Proceed(action);
        }
        if let Some((prev, until)) = self.pending
            && prev == action
            && now < until
        {
            self.pending = None;
            return GuardOutcome::Proceed(action);
        }
        self.pending = Some((action, now + CONFIRM_WINDOW));
        let reason = if signal.has_active_jobs() {
            let s = if signal.active_jobs == 1 { "" } else { "s" };
            format!("Switchyard: {} active job{s}", signal.active_jobs)
        } else {
            format!("Press {} again within 5s to confirm", action.label())
        };
        GuardOutcome::Confirm { action, secs_left: CONFIRM_WINDOW.as_secs(), reason }
    }
}

/// Ask `systemd-logind` over the system D-Bus to execute `action`.
pub fn execute(action: PowerAction) -> Result<()> {
    let conn = zbus::block_on(
        zbus::connection::Builder::system().method_timeout(Duration::from_secs(3)).build(),
    )?;
    let bus = "org.freedesktop.login1";
    let path = "/org/freedesktop/login1";
    let iface = "org.freedesktop.login1.Manager";
    match action {
        PowerAction::Suspend => {
            zbus::block_on(conn.call_method(Some(bus), path, Some(iface), "Suspend", &(true,)))?;
        }
        PowerAction::Reboot => {
            zbus::block_on(conn.call_method(Some(bus), path, Some(iface), "Reboot", &(true,)))?;
        }
        PowerAction::UefiFirmware => {
            zbus::block_on(conn.call_method(
                Some(bus),
                path,
                Some(iface),
                "SetRebootToFirmwareSetup",
                &(true,),
            ))?;
            zbus::block_on(conn.call_method(Some(bus), path, Some(iface), "Reboot", &(true,)))?;
        }
        PowerAction::PowerOff => {
            zbus::block_on(conn.call_method(Some(bus), path, Some(iface), "PowerOff", &(true,)))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use layover_core::greeter::YardStatus;

    #[test]
    fn guards_reboot_on_active_jobs_and_on_lock_screen() {
        let now = Instant::now();
        let idle = SignalRail::default();
        let busy = SignalRail { updated_at: 1, yard: YardStatus::Building, active_jobs: 2 };
        let mut g = PowerGuard::default();

        // Suspend always proceeds immediately.
        assert_eq!(
            g.request(PowerAction::Suspend, &busy, true, now),
            GuardOutcome::Proceed(PowerAction::Suspend)
        );
        // On greeter with no jobs, Reboot proceeds immediately.
        assert_eq!(
            g.request(PowerAction::Reboot, &idle, false, now),
            GuardOutcome::Proceed(PowerAction::Reboot)
        );
        // With active jobs, first click arms, second within 5s proceeds.
        assert!(matches!(
            g.request(PowerAction::Reboot, &busy, false, now),
            GuardOutcome::Confirm { .. }
        ));
        assert_eq!(
            g.request(PowerAction::Reboot, &busy, false, now + Duration::from_secs(2)),
            GuardOutcome::Proceed(PowerAction::Reboot)
        );
        // Expired window re-arms.
        assert!(matches!(
            g.request(PowerAction::PowerOff, &idle, true, now),
            GuardOutcome::Confirm { .. }
        ));
        assert!(matches!(
            g.request(PowerAction::PowerOff, &idle, true, now + Duration::from_secs(6)),
            GuardOutcome::Confirm { .. }
        ));
    }
}
