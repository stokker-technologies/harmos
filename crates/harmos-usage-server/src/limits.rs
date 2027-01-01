/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Requests per Network Address, Held Only in Memory and Forgotten Every Hour.

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};

/* === Constants === */

const WINDOW_SECONDS: i64 = 3600;
/// Beyond This Many Addresses in One Hour, Only the Limits on New Installations and Storage Apply.
const ADDRESSES: usize = 100_000;

/* === Structs === */

#[derive(Default)]
pub(crate) struct AddressLimits {
    window: i64,
    counts: HashMap<(Action, IpAddr), u32>,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Action {
    Report,
    Delete,
}

/* === Implementations === */

impl AddressLimits {
    /// Count One Request; the Error Is the Number of Seconds Until the Next Window.
    pub(crate) fn admit(&mut self, action: Action, address: IpAddr, limit: u32, now: i64) -> Result<(), i64> {
        self.forget(now);
        let key = (action, network(address));
        if self.counts.len() >= ADDRESSES && !self.counts.contains_key(&key) {
            return Ok(());
        }
        let count = self.counts.entry(key).or_default();
        if *count >= limit {
            return Err(WINDOW_SECONDS - now.rem_euclid(WINDOW_SECONDS));
        }
        *count += 1;
        Ok(())
    }

    /// Drop Every Address of an Earlier Window.
    pub(crate) fn forget(&mut self, now: i64) {
        let window = now.div_euclid(WINDOW_SECONDS);
        if window != self.window {
            self.window = window;
            self.counts = HashMap::new();
        }
    }
}

/* === Private Functions === */

/// One IPv6 Customer Usually Owns a Whole /64, So It Counts as One Address.
fn network(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V4(address) => IpAddr::V4(address),
        IpAddr::V6(address) => IpAddr::V6(Ipv6Addr::from_bits(address.to_bits() & !u128::from(u64::MAX))),
    }
}
