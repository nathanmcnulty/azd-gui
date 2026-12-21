# Opt-in Linux GTK modal qualification

Run `bash tools/gtk-modal/run.sh` immediately after the normal Ubuntu native
tests in the same checkout, toolchain and Cargo target directory. Use a
disposable Linux runner with GTK 3 development packages, Xvfb, xauth, strace,
Python 3 and permission to trace a child process. No interactive desktop or
Azure account is needed. The probe runs outside normal Cargo test discovery.

For a later approved manual validation on the reviewed draft, the proposed
extra step after **Test native code** is

```yaml
- name: Exercise GTK modal lifetime on Xvfb
  if: github.event_name == 'workflow_dispatch' && runner.os == 'Linux' && github.ref == 'refs/heads/codex/gui-owned-application-read'
  timeout-minutes: 5
  run: bash tools/gtk-modal/run.sh
```

The existing workflow has no input for extra commands. This proposal requires
a separate workflow change. Check the draft ref and SHA before dispatch.

The launcher asks Cargo offline for the exact GTK and Tokio test libraries
and builds a standalone probe. It checks the GTK linkage, creates a new X
display and uses an empty working directory and private home. Each GTK wait
has a three-second watchdog. The full Xvfb command has a 60-second timeout.
The launcher checks that the working directory stayed empty and unchanged
and that strace observed only the initial probe exec. The probe has no azd,
checkpoint, project database or cloud adapter. These checks cover the dialog
boundary. They do not establish end-to-end host behavior.

Both dialogs use the repository's picker.rs and modal.rs directly. A small
adapter supplies a GTK top-level parent on the GTK thread in place of Tauri's
window lookup and thread handoff. The probe observes a mapped transient
modal and its destruction for every case. It sends Escape through GDK,
requests a GTK window close, destroys the parent, drops the caller and
expires the remaining budget without input. It also clicks the actual
accept button after expiry while the host is still parked, and once on time.
The former must emit Accept and yield no host answer. Only the on-time
control may succeed. Tokio time is paused and advanced explicitly.
GTK dispatch and the watchdog use wall time.

Expect 14 cases followed by the unchanged-project and exec checks.
Retain the job log including the GTK library path. This qualifies synthetic
input on real GTK under Xvfb. Physical input, a live Tauri webview and
production registration remain outside this fixture.
