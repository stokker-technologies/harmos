/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Observe the Exact Process Through Its Retained Descriptor or Kernel Event

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;
// Third Party Imports
use tokio::process::Command;
// Local Imports

/* === Constants === */

#[cfg(not(target_os = "macos"))]
const OBSERVE: &str = r#"
import os, select, signal, sys
fd = os.pidfd_open(int(sys.argv[1]))
print('ready', flush=True)
control = sys.stdin.readline().strip()
if control == 'assert-exited' and not select.select([fd], [], [], 0)[0]:
    sys.exit('Managed process still running')
if control == 'kill':
    signal.pidfd_send_signal(fd, signal.SIGKILL)
select.select([fd], [], [])
os.close(fd)
"#;

// macOS Has No Process Descriptors; the Kernel Queue Keeps the Exit of the Process It Registered.
#[cfg(target_os = "macos")]
const OBSERVE: &str = r#"
import os, select, signal, sys
process = int(sys.argv[1])
queue = select.kqueue()
exit = select.kevent(process, select.KQ_FILTER_PROC, select.KQ_EV_ADD | select.KQ_EV_ONESHOT, select.KQ_NOTE_EXIT)
queue.control([exit], 0)
print('ready', flush=True)
control = sys.stdin.readline().strip()
if control == 'assert-exited':
    if not queue.control(None, 1, 0):
        sys.exit('Managed process still running')
    sys.exit()
if control == 'kill':
    os.kill(process, signal.SIGKILL)
queue.control(None, 1)
"#;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

pub(super) fn command(id: u32) -> Command {
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    let mut command = Command::new(manifest.join("../../.venv/bin/python"));
    command.args(["-c", OBSERVE, &id.to_string()]);
    command
}

/* === Tests === */
