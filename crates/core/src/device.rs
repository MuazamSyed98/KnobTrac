//! Which physical device do we listen to?
//!
//! The router keeps a list of present devices and binds to the one matching the saved
//! identity. On unplug it stops routing; on replug it re-checks identity before resuming.
//! If two present devices look identical it refuses to guess and asks the user to choose.

use serde::{Deserialize, Serialize};

use crate::input::SourceId;

/// What we know about a device across reboots. Raw Input handles change every time the
/// device is plugged in, so they are never stored.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceIdentity {
    pub vendor_id: u16,
    pub product_id: u16,
    /// HID top-level collection, e.g. 0x0C / 0x01 for Consumer Control.
    pub usage_page: u16,
    pub usage: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInstance {
    pub source: SourceId,
    pub identity: DeviceIdentity,
    /// OS device path. Stable for the same USB port, changes if moved to another port.
    pub path: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteState {
    /// No device chosen in settings.
    Unconfigured,
    /// A device is chosen but none matching is plugged in. Events are not routed.
    Waiting,
    Bound(SourceId),
    /// More than one identical device is present. The user must pick one.
    NeedsSelection(Vec<SourceId>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectError {
    NotPresent,
    IdentityMismatch,
}

#[derive(Debug, Clone)]
pub struct DeviceRouter {
    wanted: Option<DeviceIdentity>,
    preferred_path: Option<String>,
    present: Vec<DeviceInstance>,
    state: RouteState,
}

impl DeviceRouter {
    pub fn new(wanted: Option<DeviceIdentity>, preferred_path: Option<String>) -> Self {
        let state = if wanted.is_some() {
            RouteState::Waiting
        } else {
            RouteState::Unconfigured
        };
        DeviceRouter {
            wanted,
            preferred_path,
            present: Vec::new(),
            state,
        }
    }

    pub fn state(&self) -> &RouteState {
        &self.state
    }

    pub fn present(&self) -> &[DeviceInstance] {
        &self.present
    }

    pub fn preferred_path(&self) -> Option<&str> {
        self.preferred_path.as_deref()
    }

    /// Should events from `source` reach the normalizer?
    pub fn accepts(&self, source: SourceId) -> bool {
        self.state == RouteState::Bound(source)
    }

    /// Choose a different knob (e.g. after automatic detection). Re-checks present devices.
    pub fn set_wanted(
        &mut self,
        wanted: Option<DeviceIdentity>,
        preferred_path: Option<String>,
    ) -> &RouteState {
        self.wanted = wanted;
        self.preferred_path = preferred_path;
        self.state = RouteState::Waiting;
        self.resolve();
        &self.state
    }

    pub fn arrived(&mut self, inst: DeviceInstance) -> &RouteState {
        self.present.retain(|d| d.source != inst.source);
        self.present.push(inst);
        self.resolve();
        &self.state
    }

    pub fn removed(&mut self, source: SourceId) -> &RouteState {
        self.present.retain(|d| d.source != source);
        if self.state == RouteState::Bound(source) {
            self.state = RouteState::Waiting;
        }
        self.resolve();
        &self.state
    }

    /// The user picked a device. Remembers its path so the same one wins next time.
    pub fn select(&mut self, source: SourceId) -> Result<&RouteState, SelectError> {
        let inst = self
            .present
            .iter()
            .find(|d| d.source == source)
            .ok_or(SelectError::NotPresent)?;
        if self.wanted.as_ref().is_some_and(|w| *w != inst.identity) {
            return Err(SelectError::IdentityMismatch);
        }
        self.wanted = Some(inst.identity.clone());
        self.preferred_path = Some(inst.path.clone());
        self.state = RouteState::Bound(source);
        Ok(&self.state)
    }

    fn resolve(&mut self) {
        let Some(wanted) = &self.wanted else {
            self.state = RouteState::Unconfigured;
            return;
        };
        let candidates: Vec<&DeviceInstance> = self
            .present
            .iter()
            .filter(|d| &d.identity == wanted)
            .collect();
        // Stay on the current device if it is still here, so a second identical knob being
        // plugged in doesn't steal the binding.
        if let RouteState::Bound(s) = self.state {
            if candidates.iter().any(|d| d.source == s) {
                return;
            }
        }
        if let Some(p) = &self.preferred_path {
            if let Some(d) = candidates.iter().find(|d| &d.path == p) {
                self.state = RouteState::Bound(d.source);
                return;
            }
        }
        self.state = match candidates.as_slice() {
            [] => RouteState::Waiting,
            [only] => RouteState::Bound(only.source),
            many => {
                let mut ids: Vec<SourceId> = many.iter().map(|d| d.source).collect();
                ids.sort_unstable();
                RouteState::NeedsSelection(ids)
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> DeviceIdentity {
        DeviceIdentity {
            vendor_id: 0x1234,
            product_id: 0x5678,
            usage_page: 0x0C,
            usage: 0x01,
        }
    }
    fn inst(source: SourceId, path: &str) -> DeviceInstance {
        DeviceInstance {
            source,
            identity: id(),
            path: path.into(),
            name: "AIMOS".into(),
        }
    }

    #[test]
    fn unconfigured_routes_nothing() {
        let mut r = DeviceRouter::new(None, None);
        r.arrived(inst(1, "a"));
        assert_eq!(r.state(), &RouteState::Unconfigured);
        assert!(!r.accepts(1));
    }

    #[test]
    fn binds_unplugs_and_rebinds_after_identity_check() {
        let mut r = DeviceRouter::new(Some(id()), None);
        assert_eq!(r.arrived(inst(1, "a")), &RouteState::Bound(1));
        assert!(r.accepts(1));
        assert_eq!(r.removed(1), &RouteState::Waiting);
        assert!(!r.accepts(1));
        // A different device does not resume routing.
        let mut other = inst(2, "b");
        other.identity.product_id = 0x9999;
        assert_eq!(r.arrived(other), &RouteState::Waiting);
        // The knob comes back with a new handle.
        assert_eq!(r.arrived(inst(3, "a")), &RouteState::Bound(3));
    }

    #[test]
    fn identical_devices_require_a_choice() {
        let mut r = DeviceRouter::new(Some(id()), None);
        r.present.push(inst(5, "a"));
        r.present.push(inst(4, "b"));
        r.resolve();
        assert_eq!(r.state(), &RouteState::NeedsSelection(vec![4, 5]));
        assert!(!r.accepts(4) && !r.accepts(5));
        assert_eq!(r.select(5).unwrap(), &RouteState::Bound(5));
        assert_eq!(r.preferred_path(), Some("a"));
    }

    #[test]
    fn preferred_path_wins_among_identical_devices() {
        let mut r = DeviceRouter::new(Some(id()), Some("b".into()));
        r.arrived(inst(1, "a"));
        assert_eq!(r.state(), &RouteState::Bound(1));
        r.removed(1);
        r.present.push(inst(2, "a"));
        r.present.push(inst(3, "b"));
        r.resolve();
        assert_eq!(r.state(), &RouteState::Bound(3));
    }

    #[test]
    fn second_identical_device_does_not_steal_binding() {
        let mut r = DeviceRouter::new(Some(id()), None);
        r.arrived(inst(1, "a"));
        assert_eq!(r.arrived(inst(2, "b")), &RouteState::Bound(1));
    }

    #[test]
    fn select_rejects_missing_or_wrong_devices() {
        let mut r = DeviceRouter::new(Some(id()), None);
        assert_eq!(r.select(9).unwrap_err(), SelectError::NotPresent);
        let mut other = inst(2, "b");
        other.identity.vendor_id = 1;
        r.arrived(other);
        assert_eq!(r.select(2).unwrap_err(), SelectError::IdentityMismatch);
    }
}
