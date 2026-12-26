/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Hidden Managed Process Startup and Process-Tree Ownership

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    io, mem,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    ptr,
    sync::Arc,
};
// Third Party Imports
use tokio::process::{Child, Command};
use windows_sys::Win32::{
    Foundation::{ERROR_MORE_DATA, HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next},
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
            JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
        },
        Threading::{
            CREATE_SUSPENDED, INFINITE, OpenProcess, OpenThread, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, ResumeThread,
            THREAD_SUSPEND_RESUME, WaitForSingleObject,
        },
    },
};
// Local Imports

/* === Constants === */

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The Kill-on-Close Job Holding a Managed Child and Every Process It Starts.
///
/// Killing only the child would leave a launcher's interpreter running with the installation's
/// files open; closing the job, or the host's exit, ends the whole tree.
pub(super) struct Tree(Arc<OwnedHandle>);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Tree {
    /// Place the Suspended Child in Its Own Job, Then Let It Run: Nothing It Starts Escapes the Job.
    pub(super) fn own(child: &Child) -> io::Result<Self> {
        let process = child.raw_handle().ok_or_else(|| io::Error::other("the started child has already been reaped"))?;
        let id = child.id().ok_or_else(|| io::Error::other("the started child has already been reaped"))?;
        // SAFETY: Each Raw Handle Is Checked Before It Is Owned, and the Child's Handle Outlives These Calls.
        unsafe {
            let job = CreateJobObjectW(ptr::null(), ptr::null());
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = OwnedHandle::from_raw_handle(job);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let limited = SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                ptr::from_ref(&limits).cast(),
                mem::size_of_val(&limits) as u32,
            );
            if limited == 0 || AssignProcessToJobObject(job.as_raw_handle(), process) == 0 {
                return Err(io::Error::last_os_error());
            }
            resume(id)?;
            Ok(Self(Arc::new(job)))
        }
    }

    /// End Every Process Left in the Job and Await Their Exit, So None Still Holds the Installation.
    pub(super) async fn end(&self) -> io::Result<()> {
        let job = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let handle = job.as_raw_handle();
            // SAFETY: The Closure Owns the Job Handle, and Each Opened Process Handle Is Owned.
            unsafe {
                if TerminateJobObject(handle, 1) == 0 {
                    return Err(io::Error::last_os_error());
                }
                for id in members(handle)? {
                    let process = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
                    if process.is_null() {
                        continue;
                    }
                    let process = OwnedHandle::from_raw_handle(process);
                    let mut member = 0;
                    // A Reused Identifier Names a Process Outside the Job, Which Is Not Ours to Await.
                    if IsProcessInJob(process.as_raw_handle(), handle, &mut member) != 0 && member != 0 {
                        WaitForSingleObject(process.as_raw_handle(), INFINITE);
                    }
                }
            }
            Ok(())
        })
        .await
        .map_err(io::Error::other)?
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// Start the Child Hidden and Suspended Until [`Tree::own`] Has Placed It in Its Job.
pub(super) fn command(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    command
}

/// Resume the Threads of a Child Started Suspended.
fn resume(process: u32) -> io::Result<()> {
    // SAFETY: The Snapshot and Thread Handles Are Owned, and the Entry Is Sized for the Toolhelp Walk.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let snapshot = OwnedHandle::from_raw_handle(snapshot);
        let mut entry: THREADENTRY32 = mem::zeroed();
        entry.dwSize = mem::size_of::<THREADENTRY32>() as u32;
        let mut resumed = false;
        let mut more = Thread32First(snapshot.as_raw_handle(), &mut entry) != 0;
        while more {
            if entry.th32OwnerProcessID == process {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if thread.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let thread = OwnedHandle::from_raw_handle(thread);
                if ResumeThread(thread.as_raw_handle()) == u32::MAX {
                    return Err(io::Error::last_os_error());
                }
                resumed = true;
            }
            more = Thread32Next(snapshot.as_raw_handle(), &mut entry) != 0;
        }
        if resumed { Ok(()) } else { Err(io::Error::other("the suspended child has no thread to resume")) }
    }
}

/// The Identifiers of the Processes Currently in `job`.
unsafe fn members(job: HANDLE) -> io::Result<Vec<u32>> {
    let header = mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList) / mem::size_of::<usize>();
    let mut capacity = 16;
    loop {
        let mut buffer = vec![0_usize; header + capacity];
        // SAFETY: The Buffer Is Aligned for the List and Its Length Is the Byte Count Passed.
        let listed = unsafe {
            QueryInformationJobObject(
                job,
                JobObjectBasicProcessIdList,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * mem::size_of::<usize>()) as u32,
                ptr::null_mut(),
            )
        };
        let error = io::Error::last_os_error();
        if listed == 0 && error.raw_os_error() != Some(ERROR_MORE_DATA as i32) {
            return Err(error);
        }
        // SAFETY: The Header Was Written by the Query Above.
        let list = unsafe { &*buffer.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
        let (listed, assigned) = (list.NumberOfProcessIdsInList as usize, list.NumberOfAssignedProcesses as usize);
        if listed < assigned {
            capacity = assigned;
            continue;
        }
        return Ok(buffer[header..header + listed].iter().map(|&id| id as u32).collect());
    }
}

/* === Tests === */
