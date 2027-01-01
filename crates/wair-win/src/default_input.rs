//! Follow the attached pair's Headset (A2DP or HD) on the app's audio feeding thread.

use windows::Win32::Media::Audio::{ERole, eCommunications, eConsole, eMultimedia};

use crate::audio;

const ROLES: [ERole; 3] = [eConsole, eMultimedia, eCommunications];
type Defaults = [Option<String>; ROLES.len()];

/// Capture all roles together. Windows can change more than one role in a single write.
fn defaults() -> Defaults {
    ROLES.map(|role| match audio::default_input(role) {
        Ok(id) => id,
        Err(e) => {
            log::warn!("default input: reading {role:?} failed: {e}");
            None
        }
    })
}

/// One guard per attached pair. Dropping it on detach, mic disable or app exit restores
/// the inputs we took over, including the separate communications default.
pub struct DefaultInput {
    previous: Defaults,
    /// Track success per role: a failed write can retry on the next endpoint notification.
    selected: Defaults,
}

impl DefaultInput {
    /// Run before asking the service for the mic: USB arrival can itself change the defaults.
    pub fn capture() -> Self { Self { previous: defaults(), selected: Defaults::default() } }

    /// Called at attach and on the mixer's endpoint notifications. A late or renamed USB
    /// endpoint can appear at any time. Never reselect the same one over a user's choice.
    pub fn follow(&mut self, address: u64) {
        let endpoint = match audio::virtual_mic_input(address) {
            Ok(Some(id)) => id,
            Ok(None) => return,
            Err(e) => {
                log::warn!("default input: virtual mic lookup failed: {e}");
                return;
            }
        };
        if self.selected.iter().all(|id| id.as_ref() == Some(&endpoint)) { return; }
        switch(&mut self.previous, &mut self.selected, &endpoint, &defaults(), audio::set_default_input);
    }
}

fn switch(
    previous: &mut Defaults,
    selected: &mut Defaults,
    endpoint: &str,
    current: &Defaults,
    mut set: impl FnMut(ERole, &str) -> std::io::Result<()>,
) {
    for (i, role) in ROLES.into_iter().enumerate() {
        if selected[i].as_deref() == Some(endpoint) { continue; }
        // A default missing during USB arrival may have become readable since capture.
        if previous[i].is_none() {
            let Some(now) = &current[i] else { continue };
            previous[i] = Some(now.clone());
        }
        if current[i].as_deref() != Some(endpoint) {
            if let Err(e) = set(role, endpoint) {
                log::warn!("default input: switching {role:?} failed: {e}");
                continue;
            }
            log::info!("default input: {role:?} -> {endpoint}");
        }
        selected[i] = Some(endpoint.to_owned());
    }
}

/// Keep a manual selection while the headset is active. Once unplugged Windows may
/// already have picked a fallback, so restore the saved role if it is still available.
fn restore_ids<'a>(
    previous: &'a Defaults,
    selected: &Defaults,
    current: &Defaults,
    active: impl Fn(&str) -> std::io::Result<bool>,
) -> [Option<&'a str>; ROLES.len()] {
    let available = |id: &str| active(id).inspect_err(|e| log::warn!("default input: checking {id} failed: {e}")).ok();
    std::array::from_fn(|i| {
        let saved = previous[i].as_deref()?;
        let target = selected[i].as_deref()?;
        let now = current[i].as_deref();
        if saved == target || now == Some(saved) { return None; }
        if now != Some(target) && available(target)? { return None; }
        if !available(saved)? {
            log::info!("default input: previous {:?} input is unavailable", ROLES[i]);
            return None;
        }
        Some(saved)
    })
}

impl Drop for DefaultInput {
    fn drop(&mut self) {
        if self.selected.iter().all(Option::is_none) { return; }
        let restore = restore_ids(&self.previous, &self.selected, &defaults(), audio::input_active);
        for (i, id) in restore.into_iter().enumerate() {
            let Some(id) = id else { continue };
            let role = ROLES[i];
            match audio::set_default_input(role, id) {
                Ok(()) => log::info!("default input: restored {role:?} -> {id}"),
                Err(e) => log::warn!("default input: restoring {role:?} failed: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(values: [&str; 3]) -> Defaults { values.map(|v| (!v.is_empty()).then(|| v.to_owned())) }

    #[test]
    fn restores_every_role_still_on_the_virtual_mic() {
        let mut previous = ids(["a", "a", ""]);
        let mut selected = Defaults::default();
        // Windows switched the console role itself as the USB endpoint appeared.
        let mut current = ids(["mic", "a", "communications"]);
        let mut writes = Vec::new();
        switch(&mut previous, &mut selected, "mic", &current.clone(), |role, id| {
            writes.push(role);
            current[role.0 as usize] = Some(id.to_owned());
            Ok(())
        });
        assert_eq!(writes, [eMultimedia, eCommunications]);
        assert_eq!(restore_ids(&previous, &selected, &current, |_| Ok(true)), [Some("a"), Some("a"), Some("communications")]);
    }

    #[test]
    fn keeps_a_default_the_user_changed_while_the_mic_was_active() {
        let mut previous = ids(["a", "b", "c"]);
        let mut selected = ids(["mic"; 3]);
        let current = ids(["mic", "usb", "mic"]);
        switch(&mut previous, &mut selected, "mic", &current, |_, _| panic!("reselected the mic"));
        assert_eq!(restore_ids(&previous, &selected, &current, |_| Ok(true)), [Some("a"), None, Some("c")]);
    }

    #[test]
    fn restores_when_the_virtual_mic_is_already_gone() {
        let previous = ids(["a", "b", "c"]);
        let selected = ids(["mic"; 3]);
        assert_eq!(restore_ids(&previous, &selected, &ids(["x", "", "c"]), |id| Ok(id != "mic")), [Some("a"), Some("b"), None]);
    }

    #[test]
    fn skips_missing_already_selected_and_unplugged_inputs() {
        let previous = ids(["", "mic", "usb"]);
        let selected = ids(["mic"; 3]);
        assert_eq!(restore_ids(&previous, &selected, &selected, |id| Ok(id != "usb")), [None; 3]);
    }

    #[test]
    fn retries_only_failed_roles_and_keeps_the_originals_across_a_rename() {
        let mut previous = ids(["a", "a", "usb"]);
        let mut selected = Defaults::default();
        let current = ids(["mic", "mic", "usb"]);
        switch(&mut previous, &mut selected, "mic", &current, |role, _| {
            assert_eq!(role, eCommunications);
            Err(std::io::ErrorKind::PermissionDenied.into())
        });
        assert_eq!(restore_ids(&previous, &selected, &ids(["x"; 3]), |id| Ok(id != "mic")), [Some("a"), Some("a"), None]);
        switch(&mut previous, &mut selected, "mic", &ids(["manual", "mic", "usb"]), |role, _| {
            assert_eq!(role, eCommunications);
            Ok(())
        });
        assert_eq!(selected, ids(["mic"; 3]));
        switch(&mut previous, &mut selected, "renamed", &ids(["mic"; 3]), |_, _| Ok(()));
        assert_eq!(restore_ids(&previous, &selected, &ids(["renamed"; 3]), |_| Ok(true)), [Some("a"), Some("a"), Some("usb")]);
    }
}
