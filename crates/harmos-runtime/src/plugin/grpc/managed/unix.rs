/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Managed Process Commands

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{io, path::Path};

// Third Party Imports
use tokio::process::{Child, Command};

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Unix Removes Files That Are Still Open, So a Descendant Never Blocks Removing the Installation.
pub(super) struct Tree;

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Tree {
    pub(super) fn own(_child: &Child) -> io::Result<Self> {
        Ok(Self)
    }

    pub(super) async fn end(&self) -> io::Result<()> {
        Ok(())
    }
}

/* === Public Functions === */

/* === Private Functions === */

pub(super) fn command(executable: &Path) -> Command {
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut command = Command::new(executable);
    #[cfg(target_os = "linux")]
    die_with_parent(&mut command);
    command
}

/// Kill the Child When the Host Process Dies, Including the Race Where It Died Before `prctl`.
#[cfg(target_os = "linux")]
fn die_with_parent(command: &mut Command) {
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: The Hook Calls Only Async-Signal-Safe Functions and Allocates Nothing.
    #[allow(unsafe_code)]
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}

/* === Tests === */
