//! Runs the real `gpudog` binary against an in-process daemon.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpudog_daemon::gpu_inventory::StaticInventory;
mod support;
use gpudog_daemon::scheduler::Scheduler;
use gpudog_daemon::service::{discard_log, Service, ServiceConfig};
use nix::sys::signal::{kill, Signal};
use nix::unistd::Pid;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

fn scratch_socket() -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tmp/gpudog");
    std::fs::create_dir_all(&directory).unwrap();
    // Canonical, so `crates/x/../../` does not eat into the 108-byte
    // `sun_path` limit, which a worktree path already strains.
    let directory = directory.canonicalize().unwrap();
    directory.join(format!(
        "{}-{}.sock",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ))
}

fn start(gpus: u32) -> Service {
    start_ordered(gpus, &[])
}

/// [`start`] with an `allocation_order` naming these devices.
fn start_ordered(gpus: u32, order: &[u32]) -> Service {
    let config = ServiceConfig {
        socket_path: scratch_socket(),
        require_secure_directory: false,
        allocation_order: order.iter().map(|&index| support::uuid(index)).collect(),
        ..ServiceConfig::default()
    };
    Service::start(
        Arc::new(StaticInventory::new(
            (0..gpus)
                .map(|index| gpudog_daemon::gpu_inventory::GpuDevice {
                    index,
                    nvml_index: index,
                    uuid: support::uuid(index),
                    name: "mock device".into(),
                })
                .collect(),
        )),
        None,
        config,
        discard_log(),
    )
    .unwrap()
}

fn gpudog(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gpudog"));
    command.args(args).kill_on_drop(true);
    command
        .env("LD_LIBRARY_PATH", support::driver_directory())
        .env_remove("CUDA_VISIBLE_DEVICES")
        .env("CUDA_DEVICE_ORDER", "PCI_BUS_ID");
    command
}

fn run_on(service: &Service, options: &[&str], child: &[&str]) -> Command {
    let socket = service.socket_path().to_str().unwrap().to_owned();
    let mut args = vec!["run", "-s", &socket];
    args.extend_from_slice(options);
    args.push("--");
    args.extend_from_slice(child);
    gpudog(&args)
}

struct Outcome {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Runs `command` to the end. This waits until every holder of its stdout
/// and stderr has closed them, so a process that outlives `gpudog` delays
/// the result rather than failing the test. A test whose point is that a
/// process is stopped must assert the elapsed time or that process's state,
/// and should be shown to fail without the fix.
async fn output(mut command: Command) -> Outcome {
    let output = command.output().await.unwrap();
    Outcome {
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

/// Quotes `path` for an `sh -c` script, so a checkout path with spaces or
/// quotes still names one file.
fn sh_quote(path: impl AsRef<Path>) -> String {
    format!(
        "'{}'",
        path.as_ref().display().to_string().replace('\'', "'\\''")
    )
}

async fn eventually(mut condition: impl FnMut() -> bool) {
    for _ in 0..600 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("condition never became true");
}

#[tokio::test]
async fn run_hands_the_child_its_gpus_through_the_cuda_variables() {
    let service = start(4);
    let mut command = run_on(
        &service,
        &["-g", "2,0"],
        &["sh", "-c", "echo $CUDA_VISIBLE_DEVICES $CUDA_DEVICE_ORDER"],
    );
    // A pre-set value must not widen the reservation.
    command
        .env("CUDA_VISIBLE_DEVICES", "0,1,2,3")
        .env("CUDA_DEVICE_ORDER", "FASTEST_FIRST");
    let outcome = output(command).await;
    assert_eq!(outcome.code, Some(0), "{}", outcome.stderr);
    // FASTEST_FIRST is reversed in the mock: local ordinals 2 and 0 name
    // physical UUIDs 1 and 3, not daemon indices 2 and 0.
    assert_eq!(
        outcome.stdout,
        format!("{},{} PCI_BUS_ID\n", support::uuid(1), support::uuid(3))
    );
    assert!(!outcome.stderr.contains("replacing CUDA_VISIBLE_DEVICES"));
    assert!(outcome.stderr.contains(&format!(
        "gpudog: holding gpu(s) 1,3 ({},{})\n",
        support::uuid(1),
        support::uuid(3)
    )));
}

#[tokio::test]
async fn the_first_gpu_in_the_allocation_order_is_the_childs_cuda_0() {
    let service = start_ordered(3, &[2, 0]);
    let outcome = output(run_on(
        &service,
        &["-n", "2"],
        &["sh", "-c", "echo $CUDA_VISIBLE_DEVICES"],
    ))
    .await;
    assert_eq!(
        outcome.stdout.trim(),
        format!("{},{}", support::uuid(2), support::uuid(0)),
        "{}",
        outcome.stderr
    );
}

#[tokio::test]
async fn run_selects_gpus_by_uuid_within_the_callers_uuid_list() {
    let service = start(4);
    let mut command = run_on(
        &service,
        &["-g", &support::uuid(3).to_ascii_uppercase()],
        &["sh", "-c", "echo $CUDA_VISIBLE_DEVICES"],
    );
    command.env(
        "CUDA_VISIBLE_DEVICES",
        format!("{},{}", support::uuid(1), support::uuid(3)),
    );
    let outcome = output(command).await;
    assert_eq!(outcome.code, Some(0), "{}", outcome.stderr);
    assert_eq!(outcome.stdout, format!("{}\n", support::uuid(3)));
    assert!(outcome.stderr.contains(&format!(
        "gpudog: holding gpu(s) 3 ({})\n",
        support::uuid(3)
    )));
}

#[tokio::test]
async fn run_refuses_a_grant_outside_the_callers_uuid_list() {
    let service = start(2);
    let mut command = run_on(&service, &["-g", "1"], &["sh", "-c", "echo ran"]);
    command.env("CUDA_VISIBLE_DEVICES", support::uuid(0));
    let outcome = output(command).await;
    assert_eq!(outcome.code, Some(1));
    assert_eq!(outcome.stdout, "");
    assert_eq!(
        outcome.stderr,
        "gpudog: CUDA number 1 is not visible (1 visible in this CUDA environment)\n"
    );
    // The connection closed with the process, so the reservation is gone.
    eventually(|| service.with_scheduler(|s| s.free_device_count()) == 2).await;
}

#[tokio::test]
async fn run_denies_a_uuid_the_daemon_does_not_manage() {
    let service = start(2);
    let outcome = output(run_on(&service, &["-g", &support::uuid(3)], &["true"])).await;
    assert_eq!(outcome.code, Some(1));
    assert!(
        outcome.stderr.contains("is not managed by this daemon"),
        "{}",
        outcome.stderr
    );
}

#[tokio::test]
async fn run_exits_with_the_childs_status() {
    let service = start(1);
    let outcome = output(run_on(&service, &[], &["sh", "-c", "exit 7"])).await;
    assert_eq!(outcome.code, Some(7));
    if runner_ignores(Signal::SIGTERM) {
        return; // sh would ignore its own SIGTERM and exit 0
    }
    // Death by signal N is 128 + N, as a shell reports it.
    let outcome = output(run_on(&service, &[], &["sh", "-c", "kill -TERM $$"])).await;
    assert_eq!(outcome.code, Some(128 + 15));
}

#[tokio::test]
async fn a_command_that_does_not_exist_exits_127() {
    let service = start(1);
    let outcome = output(run_on(&service, &[], &["definitely-not-a-command-xyz"])).await;
    assert_eq!(outcome.code, Some(127));
    assert!(outcome.stderr.contains("cannot run the requested command"));
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;
}

#[tokio::test]
async fn the_reservation_lasts_exactly_as_long_as_the_child() {
    let service = start(1);
    let mut child = run_on(&service, &[], &["sleep", "0.4"]).spawn().unwrap();
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 0).await;
    assert!(child.wait().await.unwrap().success());
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;
}

#[tokio::test]
async fn killing_gpudog_does_not_release_gpus_the_child_still_uses() {
    // The child inherits the reservation descriptor: releasing the GPU while
    // it computes would hand it to someone else mid-job.
    let service = start(1);
    let marker = scratch_socket().with_extension("done");
    let started = marker.with_extension("started");
    let script = format!(
        "touch {}; sleep 0.5; touch {}",
        sh_quote(&started),
        sh_quote(&marker)
    );
    let mut child = run_on(&service, &[], &["sh", "-c", &script])
        .spawn()
        .unwrap();
    // Wait for the command itself, not just the grant: killed between the
    // grant and the spawn, `gpudog` would rightly release the GPUs.
    eventually(|| started.exists()).await;
    assert_eq!(service.with_scheduler(Scheduler::free_device_count), 0);

    kill(Pid::from_raw(child.id().unwrap() as i32), Signal::SIGKILL).unwrap();
    child.wait().await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(service.with_scheduler(Scheduler::free_device_count), 0);

    eventually(|| marker.exists()).await;
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;
    std::fs::remove_file(&marker).unwrap();
    std::fs::remove_file(&started).unwrap();
}

#[tokio::test]
async fn sigterm_is_forwarded_to_the_child() {
    if runner_ignores(Signal::SIGTERM) {
        return;
    }
    let service = start(1);
    // sh touches the marker once its trap is installed, so the signal can
    // never arrive before it.
    let trapped = scratch_socket().with_extension("trapped");
    let script = format!(
        "trap 'exit 42' TERM; touch {}; sleep 5 & wait",
        sh_quote(&trapped)
    );
    let mut child = run_on(&service, &[], &["sh", "-c", &script])
        .spawn()
        .unwrap();
    eventually(|| trapped.exists()).await;
    kill(Pid::from_raw(child.id().unwrap() as i32), Signal::SIGTERM).unwrap();
    assert_eq!(child.wait().await.unwrap().code(), Some(42));
    std::fs::remove_file(&trapped).unwrap();
}

/// True when this test process started with `signal` ignored, for example
/// `cargo test &` in a non-interactive shell. `gpudog` then rightly passes
/// SIG_IGN on, and sh cannot trap a signal ignored on entry, so tests that
/// rely on the default disposition skip rather than fail.
fn runner_ignores(signal: Signal) -> bool {
    let ignored = sig_ign(&std::fs::read_to_string("/proc/self/status").unwrap());
    let skip = ignored & (1 << (signal as i32 - 1)) != 0;
    if skip {
        eprintln!("skipped: the test runner started with {signal} ignored");
    }
    skip
}

/// Sends `signal` to the whole process group led by `leader`, as a terminal
/// does to its foreground job on Ctrl-C, Ctrl-\ or hangup.
fn signal_group(leader: &tokio::process::Child, signal: Signal) {
    nix::sys::signal::killpg(Pid::from_raw(leader.id().unwrap() as i32), signal).unwrap();
}

#[tokio::test]
async fn terminal_signals_wait_for_the_command_and_return_its_status() {
    // The command traps the signal and takes a while to clean up; `gpudog`
    // must outlive the signal and report the command's own status. A
    // non-interactive sh cannot trap a signal ignored on entry, so this
    // also proves the child did not inherit SIG_IGN.
    for (signal, name) in [
        (Signal::SIGINT, "INT"),
        (Signal::SIGQUIT, "QUIT"),
        (Signal::SIGHUP, "HUP"),
    ] {
        if runner_ignores(signal) {
            continue;
        }
        let service = start(1);
        let ready = scratch_socket().with_extension("trapped");
        let script = format!(
            "trap 'kill $!; sleep 0.3; exit 5' {name}; touch {}; sleep 5 & wait",
            sh_quote(&ready)
        );
        let mut command = run_on(&service, &[], &["sh", "-c", &script]);
        command.process_group(0).stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        eventually(|| ready.exists()).await; // the trap is installed
        signal_group(&child, signal);
        let status = child.wait().await.unwrap();
        assert_eq!(status.code(), Some(5), "{name}: {status:?}");
        eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;
        std::fs::remove_file(&ready).unwrap();
    }
}

/// A python command that calls the function of `os` named by its first
/// argument, creates the file named by its second, and exits with the number
/// of terminal signals it got.
const COUNT_SIGNALS: &str = "import os, signal, sys, time\n\
    getattr(os, sys.argv[1])()\n\
    got = []\n\
    for s in (signal.SIGINT, signal.SIGQUIT, signal.SIGHUP):\n    \
        signal.signal(s, lambda number, _: got.append(number))\n\
    open(sys.argv[2], 'w').close()\n\
    end = time.monotonic() + (0.5 if sys.argv[1] == 'setsid' else 10)\n\
    while not got and time.monotonic() < end: time.sleep(0.02)\n\
    time.sleep(0.3)\n\
    sys.exit(len(got))";

/// What [`COUNT_SIGNALS`] calls, and how often it then gets a signal: in
/// `gpudog`'s process group, in its own, as under `timeout`, and in its own
/// session, which has left the terminal.
const DELIVERIES: [(&str, i32); 3] = [("getpid", 1), ("setpgrp", 1), ("setsid", 0)];

#[tokio::test]
async fn terminal_signals_reach_a_command_in_its_own_process_group_once() {
    for signal in [Signal::SIGINT, Signal::SIGQUIT, Signal::SIGHUP] {
        if runner_ignores(signal) {
            continue;
        }
        for (leave, deliveries) in DELIVERIES {
            let service = start(1);
            let ready = scratch_socket().with_extension("ready");
            let command = [
                "python3",
                "-c",
                COUNT_SIGNALS,
                leave,
                ready.to_str().unwrap(),
            ];
            let mut child = run_on(&service, &[], &command)
                .process_group(0)
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            eventually(|| ready.exists()).await;
            signal_group(&child, signal);
            let status = child.wait().await.unwrap();
            assert_eq!(status.code(), Some(deliveries), "{signal} {leave}");
            std::fs::remove_file(&ready).unwrap();
        }
    }
}

#[tokio::test]
async fn ctrl_c_stops_a_command_under_timeout() {
    if runner_ignores(Signal::SIGINT) {
        return;
    }
    let service = start(1);
    let ready = scratch_socket().with_extension("ready");
    // `:`, not `touch`: bash ignores a SIGINT that arrives while it waits for
    // a command that then succeeds.
    let script = format!(": > {}; exec sleep 30", sh_quote(&ready));
    let mut child = run_on(&service, &[], &["timeout", "30", "sh", "-c", &script])
        .process_group(0)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    eventually(|| ready.exists()).await;
    signal_group(&child, Signal::SIGINT);
    tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("Ctrl-C must stop the command")
        .unwrap();
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;
    std::fs::remove_file(&ready).unwrap();
}

#[tokio::test]
async fn a_closed_terminal_reaches_the_command_of_a_session_leader_once() {
    // As under `ssh -t host gpudog run ...`: the kernel sends SIGHUP only to
    // `gpudog`, which leads the session of the terminal.
    if runner_ignores(Signal::SIGHUP) {
        return;
    }
    let close_terminal = "import os, pty, sys, time\n\
        pid, terminal = pty.fork()\n\
        if pid == 0: os.execv(sys.argv[2], sys.argv[2:])\n\
        while not os.path.exists(sys.argv[1]): time.sleep(0.02)\n\
        os.close(terminal)\n\
        sys.exit(os.WEXITSTATUS(os.waitpid(pid, 0)[1]))";
    for (leave, deliveries) in DELIVERIES {
        let service = start(1);
        let ready = scratch_socket().with_extension("ready");
        let mut command = from_shell("python3", close_terminal);
        command
            .arg(&ready)
            .args([env!("CARGO_BIN_EXE_gpudog"), "run", "-s"])
            .arg(service.socket_path())
            .args(["--", "python3", "-c", COUNT_SIGNALS, leave])
            .arg(&ready);
        let status = command.status().await.unwrap();
        assert_eq!(status.code(), Some(deliveries), "{leave}");
        eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;
        std::fs::remove_file(&ready).unwrap();
    }
}

/// `shell -c script` in the environment [`gpudog`] sets, for a script that
/// prepares signals or a terminal before it runs `gpudog`.
fn from_shell(shell: &str, script: &str) -> Command {
    let mut command = Command::new(shell);
    command
        .arg("-c")
        .arg(script)
        .kill_on_drop(true)
        .env("LD_LIBRARY_PATH", support::driver_directory())
        .env_remove("CUDA_VISIBLE_DEVICES")
        .env("CUDA_DEVICE_ORDER", "PCI_BUS_ID");
    command
}

/// The mask in the `SigIgn:` line of `status`, from /proc/self/status.
fn sig_ign(status: &str) -> u64 {
    status
        .lines()
        .find_map(|line| line.strip_prefix("SigIgn:"))
        .map(|mask| u64::from_str_radix(mask.trim(), 16).unwrap())
        .expect("a SigIgn line")
}

#[tokio::test]
async fn signals_ignored_on_entry_stay_ignored_for_the_command() {
    // `nohup gpudog run ...` must still protect the command from SIGHUP:
    // catching an ignored signal would reset it to the default on exec.
    let service = start(1);
    let script = format!(
        "trap '' HUP INT QUIT; exec {} run -s {} -- sh -c 'grep SigIgn /proc/self/status'",
        sh_quote(env!("CARGO_BIN_EXE_gpudog")),
        sh_quote(service.socket_path())
    );
    let outcome = output(from_shell("sh", &script)).await;
    assert_eq!(outcome.code, Some(0), "{}", outcome.stderr);
    // Bits 0, 1, 2: SIGHUP, SIGINT, SIGQUIT.
    assert_eq!(sig_ign(&outcome.stdout) & 0x7, 0x7, "{}", outcome.stdout);
}

#[tokio::test]
async fn the_commands_status_survives_an_ignored_sigchld() {
    // With SIGCHLD ignored the kernel reaps children itself, status and all.
    let service = start(1);
    let print_mask = "grep SigIgn /proc/self/status";
    // bash: dash silently does not ignore SIGCHLD.
    let script = format!(
        "trap '' CHLD; {print_mask}; exec {} run -s {} -- sh -c '{print_mask}; exit 7'",
        sh_quote(env!("CARGO_BIN_EXE_gpudog")),
        sh_quote(service.socket_path())
    );
    let outcome = output(from_shell("bash", &script)).await;
    assert_eq!(outcome.code, Some(7), "{}", outcome.stderr);
    // The price: the command does not start with SIGCHLD ignored.
    let sigchld = 1 << (Signal::SIGCHLD as i32 - 1);
    let ignored: Vec<bool> = outcome
        .stdout
        .lines()
        .map(|line| sig_ign(line) & sigchld != 0)
        .collect();
    assert_eq!(ignored, [true, false], "{}", outcome.stdout);
}

#[tokio::test]
async fn a_command_killed_by_sigint_ends_gpudog_by_sigint_quietly() {
    if runner_ignores(Signal::SIGINT) {
        return;
    }
    // bash stops a script loop on Ctrl-C only if the job died of SIGINT.
    use std::os::unix::process::ExitStatusExt;
    let service = start(1);
    let mut command = run_on(&service, &[], &["sh", "-c", "kill -INT $$"]);
    command.stderr(Stdio::piped());
    let output = command.output().await.unwrap();
    assert_eq!(output.status.signal(), Some(Signal::SIGINT as i32));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stderr.contains("killed by signal"), "{stderr}");
}

#[tokio::test]
async fn a_command_killed_by_a_signal_is_reported_except_sigpipe() {
    let service = start(1);
    let outcome = output(run_on(&service, &[], &["sh", "-c", "kill -KILL $$"])).await;
    assert_eq!(outcome.code, Some(128 + 9));
    assert!(
        outcome
            .stderr
            .contains("gpudog: the command was killed by signal 9 (SIGKILL)\n"),
        "{}",
        outcome.stderr
    );
    let outcome = output(run_on(&service, &[], &["sh", "-c", "kill -PIPE $$"])).await;
    assert_eq!(outcome.code, Some(128 + 13));
    assert!(
        !outcome.stderr.contains("killed by signal"),
        "{}",
        outcome.stderr
    );
}

#[tokio::test]
async fn ctrl_c_while_waiting_still_cancels_the_request() {
    if runner_ignores(Signal::SIGINT) {
        return;
    }
    use std::os::unix::process::ExitStatusExt;
    let service = start(1);
    // Long enough that the waiting request cannot be granted under load.
    let mut holder = run_on(&service, &[], &["sleep", "30"])
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 0).await;
    let marker = scratch_socket().with_extension("ran");
    let script = format!("touch {}", sh_quote(&marker));
    let mut command = run_on(&service, &[], &["sh", "-c", &script]);
    command.process_group(0).stderr(Stdio::piped());
    let mut waiting = command.spawn().unwrap();
    let mut lines = BufReader::new(waiting.stderr.take().unwrap()).lines();
    let line = lines.next_line().await.unwrap().unwrap();
    assert!(line.contains("waiting for GPUs"), "{line}");
    signal_group(&waiting, Signal::SIGINT);
    let status = waiting.wait().await.unwrap();
    assert_eq!(status.signal(), Some(Signal::SIGINT as i32));
    kill(Pid::from_raw(holder.id().unwrap() as i32), Signal::SIGTERM).unwrap();
    holder.wait().await.unwrap();
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;
    assert!(!marker.exists(), "the command must never start");
}

#[tokio::test]
async fn a_queued_run_says_so_and_then_runs() {
    if runner_ignores(Signal::SIGTERM) {
        return; // the holder's sleep would inherit SIG_IGN and run its 30 s
    }
    let service = start(1);
    // The holder runs until the waiting line is read, so the second run
    // queues however slowly it starts.
    let mut holder = run_on(&service, &[], &["sleep", "30"]).spawn().unwrap();
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 0).await;
    let mut waiting = run_on(&service, &[], &["true"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(waiting.stderr.take().unwrap()).lines();
    let line = lines.next_line().await.unwrap().unwrap();
    assert_eq!(line, "gpudog: waiting for GPUs (queue position 0)");
    kill(Pid::from_raw(holder.id().unwrap() as i32), Signal::SIGTERM).unwrap();
    holder.wait().await.unwrap();
    assert_eq!(waiting.wait().await.unwrap().code(), Some(0));
}

#[tokio::test]
async fn a_queued_run_that_times_out_reports_the_daemon_denial() {
    if runner_ignores(Signal::SIGTERM) {
        return; // the holder's sleep would inherit SIG_IGN and run its 30 s
    }
    let service = start(1);
    let mut holder = run_on(&service, &[], &["sleep", "30"]).spawn().unwrap();
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 0).await;
    let outcome = output(run_on(
        &service,
        &["-t", "300ms"],
        &["sh", "-c", "echo ran"],
    ))
    .await;
    kill(Pid::from_raw(holder.id().unwrap() as i32), Signal::SIGTERM).unwrap();
    holder.wait().await.unwrap();
    assert_eq!(outcome.code, Some(1));
    assert!(outcome.stdout.is_empty(), "the command must not run");
    assert_eq!(outcome.stderr,
        "gpudog: waiting for GPUs (queue position 0)\ngpudog: timed out waiting for GPUs: no GPU became available before the deadline\n");
}

#[tokio::test]
async fn a_denial_is_reported_and_fails() {
    let service = start(2);
    let outcome = output(run_on(&service, &["-n", "3"], &["true"])).await;
    assert_eq!(outcome.code, Some(1));
    assert_eq!(
        outcome.stderr,
        "gpudog: request can never be satisfied: requested 3 GPUs but this host has only 2 GPUs\n"
    );
}

#[tokio::test]
async fn a_bad_option_is_refused_before_connecting() {
    // No daemon at this path: the option error must come first.
    let socket = scratch_socket();
    let outcome = output(gpudog(&[
        "run",
        "-s",
        socket.to_str().unwrap(),
        "-t",
        "0",
        "--",
        "true",
    ]))
    .await;
    assert_eq!(outcome.code, Some(1));
    assert_eq!(
        outcome.stderr,
        "gpudog: --timeout must be greater than zero; omit --timeout to wait indefinitely\n"
    );
}

#[tokio::test]
async fn an_attached_option_value_is_refused_before_connecting() {
    // No daemon at this path: the usage error must come first.
    let socket = scratch_socket();
    let outcome = output(gpudog(&[
        "run",
        "-s",
        socket.to_str().unwrap(),
        "-t150ms",
        "--",
        "true",
    ]))
    .await;
    assert_eq!(outcome.code, Some(2));
    assert!(
        outcome
            .stderr
            .starts_with("error: write '-t 150ms', not '-t150ms' (to run"),
        "{}",
        outcome.stderr
    );
}

#[tokio::test]
async fn health_reports_a_responding_daemon() {
    let service = start(1);
    let socket = service.socket_path().to_str().unwrap().to_owned();
    let outcome = output(gpudog(&["health", "-s", &socket])).await;
    assert_eq!(outcome.code, Some(0));
    assert_eq!(
        outcome.stdout,
        format!("gpudogd is responding on {socket}\n")
    );
}

#[tokio::test]
async fn health_succeeds_even_if_nobody_reads_its_output() {
    let service = start(1);
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut command = gpudog(&["health", "-s", service.socket_path().to_str().unwrap()]);
    command.stdout(writer).stderr(Stdio::piped());
    // Not `output()`, which would replace stdout.
    let result = command.spawn().unwrap().wait_with_output().await.unwrap();
    assert_eq!(String::from_utf8(result.stderr).unwrap(), "");
    assert_eq!(result.status.code(), Some(0));
}

#[tokio::test]
async fn a_missing_daemon_is_explained() {
    let socket = scratch_socket();
    let outcome = output(gpudog(&["health", "-s", socket.to_str().unwrap()])).await;
    assert_eq!(outcome.code, Some(1));
    assert_eq!(
        outcome.stderr,
        format!(
            "gpudog: cannot reach gpudogd at {}: No such file or directory\ngpudog: is gpudogd running?\n",
            socket.display()
        )
    );
}

#[tokio::test]
async fn dash_draws_the_machine_and_keeps_polling() {
    let service = start(2);
    let _holder = run_on(&service, &[], &["sleep", "5"]).spawn().unwrap();
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;

    let socket = service.socket_path().to_str().unwrap().to_owned();
    let mut dash = gpudog(&["dash", "-s", &socket, "-r", "1"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(dash.stdout.take().unwrap()).lines();
    let mut seen = Vec::new();
    let mut frames = 0;
    while let Ok(Ok(Some(line))) =
        tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await
    {
        if line.starts_with("GPUDog:") {
            frames += 1;
            if frames == 2 {
                break;
            }
        }
        seen.push(line);
    }
    assert_eq!(frames, 2, "dash stopped polling:\n{}", seen.join("\n"));
    let text = seen.join("\n");
    assert!(text.contains("GPUDog: 2 GPUs, 1 free, 0 waiting"), "{text}");
    assert!(text.contains("sleep 5"), "{text}");
    // Not a terminal, so no screen-clearing escape codes.
    assert!(!text.contains('\x1b'));
}

#[tokio::test]
async fn reservation_only_dash_hides_daemon_process_rows() {
    let service = start(2);
    let socket = service.socket_path().to_str().unwrap();
    let mut process = gpudog(&["dash", "--no-gpu-processes", "-s", socket, "-r", "1"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(process.stdout.take().unwrap()).lines();
    let found = tokio::time::timeout(Duration::from_secs(3), async {
        while let Ok(Some(line)) = lines.next_line().await {
            if line.contains("GPU process rows hidden (--no-gpu-processes)") {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    process.kill().await.unwrap();
    process.wait().await.unwrap();
    assert!(found, "dashboard did not disable process inspection");
    assert_eq!(service.with_scheduler(Scheduler::free_device_count), 2);
}

#[tokio::test]
async fn a_file_that_is_not_executable_exits_126() {
    let service = start(1);
    let script = scratch_socket().with_extension("sh");
    std::fs::write(&script, "#!/bin/sh\ntrue\n").unwrap();
    let outcome = output(run_on(&service, &[], &[script.to_str().unwrap()])).await;
    assert_eq!(outcome.code, Some(126), "{}", outcome.stderr);
    std::fs::remove_file(&script).unwrap();
}

#[tokio::test]
async fn arguments_that_are_not_utf8_reach_the_child_unchanged() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let service = start(1);
    let socket = service.socket_path().to_str().unwrap().to_owned();
    let raw = OsStr::from_bytes(b"caf\xe9");
    let mut command = gpudog(&["run", "-s", &socket, "--", "printf", "%s"]);
    command.arg(raw);
    let output = command.output().await.unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"caf\xe9");
}

#[tokio::test]
async fn run_narrows_a_count_request_to_the_callers_uuid_list() {
    let service = start(4);
    let mut command = run_on(
        &service,
        &["-n", "2"],
        &["sh", "-c", "echo $CUDA_VISIBLE_DEVICES"],
    );
    command.env(
        "CUDA_VISIBLE_DEVICES",
        format!(
            "{},{},{}",
            support::uuid(3),
            support::uuid(1),
            support::uuid(3)
        ),
    );
    let outcome = output(command).await;
    assert_eq!(outcome.code, Some(0), "{}", outcome.stderr);
    assert_eq!(
        outcome.stdout,
        format!("{},{}\n", support::uuid(1), support::uuid(3))
    );

    let mut command = run_on(&service, &["-n", "2"], &["true"]);
    command.env("CUDA_VISIBLE_DEVICES", support::uuid(3));
    let outcome = output(command).await;
    assert_eq!(outcome.code, Some(1));
    assert!(
        outcome
            .stderr
            .contains("requested 2 GPUs but only 1 visible in this CUDA environment"),
        "{}",
        outcome.stderr
    );
}

#[tokio::test]
async fn an_invalid_inherited_list_never_becomes_unrestricted() {
    let service = start(2);
    let mut inherited: Vec<String> = (0..1099).map(|i| format!("GPU-other-{i}")).collect();
    inherited.push(support::uuid(1));
    let mut command = run_on(
        &service,
        &["-g", "1"],
        &["sh", "-c", "echo $CUDA_VISIBLE_DEVICES"],
    );
    command.env("CUDA_VISIBLE_DEVICES", inherited.join(","));
    let outcome = output(command).await;
    assert_eq!(outcome.code, Some(1), "{}", outcome.stderr);
    assert_eq!(outcome.stdout, "");

    // CUDA stops at the first invalid entry. No fallback to all GPUs.
    let mut command = run_on(&service, &[], &["true"]);
    command.env("CUDA_VISIBLE_DEVICES", inherited.join(","));
    let outcome = output(command).await;
    assert_eq!(outcome.code, Some(1));
    assert!(
        outcome
            .stderr
            .contains("no GPUs are visible in this CUDA environment"),
        "{}",
        outcome.stderr
    );
}

#[tokio::test]
async fn numeric_visibility_reorders_local_indices_and_narrows_count() {
    let service = start(4);
    for options in [vec!["-g", "0"], vec!["-n", "1"]] {
        let mut command = run_on(
            &service,
            &options,
            &["sh", "-c", "echo $CUDA_VISIBLE_DEVICES"],
        );
        command.env("CUDA_VISIBLE_DEVICES", "2,3");
        let outcome = output(command).await;
        assert_eq!(outcome.code, Some(0), "{}", outcome.stderr);
        assert_eq!(outcome.stdout, format!("{}\n", support::uuid(2)));
    }
}

#[tokio::test]
async fn empty_negative_and_out_of_range_visibility_never_runs_a_child() {
    let service = start(4);
    for inherited in ["", "-1", "99", "99,0"] {
        let mut command = run_on(&service, &[], &["echo", "must-not-run"]);
        command.env("CUDA_VISIBLE_DEVICES", inherited);
        let outcome = output(command).await;
        assert_eq!(outcome.code, Some(1), "{}", outcome.stderr);
        assert!(outcome.stdout.is_empty());
        assert!(outcome
            .stderr
            .contains("no GPUs are visible in this CUDA environment"));
        assert_eq!(service.with_scheduler(Scheduler::free_device_count), 4);
    }
}

#[tokio::test]
async fn a_uuid_outside_numeric_visibility_is_rejected_before_acquisition() {
    let service = start(4);
    let mut command = run_on(
        &service,
        &["-g", &support::uuid(0)],
        &["echo", "must-not-run"],
    );
    command.env("CUDA_VISIBLE_DEVICES", "1");
    let outcome = output(command).await;
    assert_eq!(outcome.code, Some(1));
    assert!(outcome.stdout.is_empty());
    assert!(outcome
        .stderr
        .contains("not visible in this CUDA environment"));
    assert_eq!(service.with_scheduler(Scheduler::free_device_count), 4);
}

#[tokio::test]
async fn mig_detection_and_failed_mig_observation_fail_closed() {
    let service = start(4);
    for flag in [
        "MOCK_MIG_ENABLED",
        "MOCK_MIG_FAILURE",
        "MOCK_MIG_HANDLE",
        "MOCK_MIG_HANDLE_ERROR",
    ] {
        let mut command = run_on(&service, &[], &["echo", "must-not-run"]);
        command.env(flag, "1");
        let outcome = output(command).await;
        assert_eq!(outcome.code, Some(1), "{}", outcome.stderr);
        assert!(outcome.stdout.is_empty());
        assert!(outcome.stderr.contains("MIG"));
        assert_eq!(service.with_scheduler(Scheduler::free_device_count), 4);
    }
    let mut command = run_on(&service, &[], &["true"]);
    command.env("CUDA_VISIBLE_DEVICES", "MIG-abc");
    assert!(output(command).await.stderr.contains("unsupported MIG"));
}

#[tokio::test]
async fn cuda_failures_never_fall_back_to_nvml_devices() {
    let service = start(4);
    for flag in [
        "MOCK_CUDA_INIT_ERROR",
        "MOCK_CUDA_COUNT_ERROR",
        "MOCK_CUDA_NO_DEVICE",
    ] {
        let mut command = run_on(&service, &[], &["echo", "must-not-run"]);
        command.env(flag, "1");
        let result = output(command).await;
        assert_eq!(result.code, Some(1), "{}", result.stderr);
        assert!(result.stdout.is_empty());
        assert_eq!(service.with_scheduler(Scheduler::free_device_count), 4);
    }
}

#[tokio::test]
async fn explicitly_unsupported_mig_queries_do_not_hide_non_mig_devices() {
    let service = start(4);
    let mut command = run_on(&service, &[], &["echo", "ran"]);
    command.env("MOCK_MIG_UNSUPPORTED", "1");
    let result = output(command).await;
    assert_eq!(result.code, Some(0), "{}", result.stderr);
    assert_eq!(result.stdout, "ran\n");
}

#[tokio::test]
async fn missing_cuda_symbols_do_not_panic_out_of_visibility_discovery() {
    let service = start(4);
    let mut command = run_on(&service, &[], &["echo", "must-not-run"]);
    command.env("LD_LIBRARY_PATH", support::missing_uuid_directory());
    let result = output(command).await;
    assert_eq!(result.code, Some(1), "{}", result.stderr);
    assert!(result.stdout.is_empty());
    assert!(result
        .stderr
        .contains("CUDA driver unavailable or missing required symbols"));
    assert!(!result.stderr.contains("panicked"), "{}", result.stderr);
    assert_eq!(service.with_scheduler(Scheduler::free_device_count), 4);
}

#[tokio::test]
async fn inconsistent_nvml_identity_is_not_used_as_a_fallback() {
    let service = start(4);
    let mut command = run_on(&service, &[], &["echo", "must-not-run"]);
    command.env("MOCK_UUID_MISMATCH", "1");
    let result = output(command).await;
    assert_eq!(result.code, Some(1), "{}", result.stderr);
    assert!(result.stdout.is_empty());
    assert!(result
        .stderr
        .contains("NVML UUID disagrees with CUDA device"));
    assert_eq!(service.with_scheduler(Scheduler::free_device_count), 4);
}

/// A one-GPU daemon whose grants carry a hold limit of `max_hold_ms`.
fn start_holding_for(max_hold_ms: u64) -> Service {
    let config = ServiceConfig {
        socket_path: scratch_socket(),
        require_secure_directory: false,
        max_hold_ms,
        ..ServiceConfig::default()
    };
    Service::start(
        Arc::new(StaticInventory::new(vec![
            gpudog_daemon::gpu_inventory::GpuDevice {
                index: 0,
                nvml_index: 0,
                uuid: support::uuid(0),
                name: "mock device".into(),
            },
        ])),
        None,
        config,
        discard_log(),
    )
    .unwrap()
}

fn is_running(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            stat.rsplit_once(')')
                .map(|(_, rest)| !rest.trim_start().starts_with('Z'))
        })
        .unwrap_or(false)
}

#[tokio::test]
async fn the_hold_limit_stops_the_command_and_frees_its_gpus() {
    if runner_ignores(Signal::SIGTERM) {
        return;
    }
    let service = start_holding_for(300);
    let started = std::time::Instant::now();
    let result = output(run_on(&service, &[], &["sleep", "30"])).await;
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(result.code, Some(143), "{}", result.stderr);
    assert!(
        result.stderr.starts_with(&format!(
            "gpudog: holding gpu(s) 0 ({}); hold limit 300ms\n",
            support::uuid(0)
        )),
        "{}",
        result.stderr
    );
    assert!(result.stderr.contains(
        "gpudog: the hold limit of 300ms has ended; stopping the command (SIGKILL in 30s)\n"
    ));
    assert!(!result.stderr.contains("sent SIGKILL"), "{}", result.stderr);
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;
}

#[tokio::test]
async fn the_hold_limit_also_stops_what_a_wrapper_started() {
    if runner_ignores(Signal::SIGTERM) {
        return;
    }
    // The shell dies of SIGTERM at once; without stopping its child too,
    // `sleep` would keep the reservation descriptor, and the GPU, for 30 s.
    // Long enough for the shell to write the pid file first, on a busy runner.
    let service = start_holding_for(1500);
    let pid_file = scratch_socket().with_extension("pid");
    let script = format!("sleep 30 & echo $! > {}; wait", sh_quote(&pid_file));
    let started = std::time::Instant::now();
    let result = output(run_on(&service, &[], &["sh", "-c", &script])).await;
    // `output` also waits for the pipes, which a surviving `sleep` holds:
    // the time is what shows it was stopped, not left to run its 30 s.
    assert!(started.elapsed() < Duration::from_secs(15));
    assert_eq!(result.code, Some(143), "{}", result.stderr);
    let sleeper: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    eventually(|| !is_running(sleeper)).await;
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;
    std::fs::remove_file(&pid_file).unwrap();
}

#[tokio::test]
async fn the_hold_limit_stops_children_of_a_command_whose_name_is_not_utf8() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    if runner_ignores(Signal::SIGTERM) {
        return;
    }
    // Long enough for the shell to write the pid file first, on a busy runner.
    let service = start_holding_for(1500);
    let directory = scratch_socket().with_extension("names");
    std::fs::create_dir(&directory).unwrap();
    let shell = directory.join(OsStr::from_bytes(b"caf\xe9"));
    std::os::unix::fs::symlink("/bin/sh", &shell).unwrap();
    // The child has such a name too, and starts one that has not.
    let pid_file = directory.join("pid");
    let mut command = run_on(&service, &[], &[]);
    command.arg(&shell).args([
        "-c",
        "\"$0\" -c 'sleep 30 & echo $! > \"$0\"; wait' \"$1\" & wait",
    ]);
    command.arg(&shell).arg(&pid_file);
    let started = std::time::Instant::now();
    let result = output(command).await;
    // A surviving `sleep 30` would hold the pipes for 30 s.
    assert!(started.elapsed() < Duration::from_secs(15));
    assert_eq!(result.code, Some(143), "{}", result.stderr);
    let sleeper = std::fs::read_to_string(&pid_file).unwrap();
    let sleeper: i32 = sleeper.trim().parse().unwrap();
    eventually(|| !is_running(sleeper)).await;
    std::fs::remove_dir_all(&directory).unwrap();
}

#[tokio::test]
async fn a_command_that_ignores_sigterm_is_killed_after_the_grace_period() {
    // Long enough for the shell to install its trap first, on a busy runner.
    let service = start_holding_for(1500);
    let started = scratch_socket().with_extension("ignoring");
    // Both the shell and `sleep` ignore SIGTERM; `sleep` inherits SIG_IGN.
    let script = format!("trap '' TERM; touch {}; sleep 30", sh_quote(&started));
    let mut command = run_on(&service, &[], &["sh", "-c", &script]);
    command.env("GPUDOG_TEST_HOLD_GRACE_MS", "300");
    let result = output(command).await;
    assert_eq!(result.code, Some(137), "{}", result.stderr);
    assert!(
        result.stderr.contains("(SIGKILL in 300ms)"),
        "{}",
        result.stderr
    );
    assert!(
        result
            .stderr
            .contains("gpudog: the command did not stop after SIGTERM; sent SIGKILL\n"),
        "{}",
        result.stderr
    );
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;
    std::fs::remove_file(&started).unwrap();
}

#[tokio::test]
async fn survivors_of_an_exited_command_are_killed_with_what_they_started() {
    if runner_ignores(Signal::SIGTERM) {
        return;
    }
    // The command exits at SIGTERM. A worker it started ignores SIGTERM and,
    // when it arrives, starts another process, which was not there at the
    // limit. Both must be killed when the grace period ends, after the
    // command itself has gone.
    let service = start_holding_for(1500);
    let base = scratch_socket();
    let ready = base.with_extension("ready");
    let late = base.with_extension("late");
    let worker = base.with_extension("worker.sh");
    std::fs::write(
        &worker,
        format!(
            "trap 'sleep 30 & echo $! > {late}' TERM\ntouch {ready}\nwhile :; do sleep 0.05; done\n",
            late = sh_quote(&late),
            ready = sh_quote(&ready),
        ),
    )
    .unwrap();
    let script = format!(
        "sh {} & trap 'exit 0' TERM; while :; do sleep 0.05; done",
        sh_quote(&worker)
    );
    let mut command = run_on(&service, &[], &["sh", "-c", &script]);
    command.env("GPUDOG_TEST_HOLD_GRACE_MS", "1000");
    let started = std::time::Instant::now();
    let result = output(command).await;
    // As above: a surviving `sleep 30` would hold the pipes for 30 s.
    assert!(started.elapsed() < Duration::from_secs(15));
    // The command's own status: it exited by itself.
    assert_eq!(result.code, Some(0), "{}", result.stderr);
    assert!(
        ready.exists(),
        "the worker never started: {}",
        result.stderr
    );
    assert!(
        result
            .stderr
            .contains("gpudog: the command did not stop after SIGTERM; sent SIGKILL\n"),
        "{}",
        result.stderr
    );
    let late_pid: i32 = std::fs::read_to_string(&late)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    eventually(|| !is_running(late_pid)).await;
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;
    for file in [&ready, &late, &worker] {
        std::fs::remove_file(file).unwrap();
    }
}

#[tokio::test]
async fn what_a_worker_starts_before_exiting_is_killed_while_the_command_runs() {
    if runner_ignores(Signal::SIGTERM) {
        return;
    }
    // The command ignores SIGTERM and keeps running. A worker it started
    // starts another process at SIGTERM and exits two seconds later, so that
    // process is reparented long before SIGKILL: only a search made while
    // the worker lived can find it.
    let service = start_holding_for(1500);
    let base = scratch_socket();
    let ready = base.with_extension("ready");
    let late = base.with_extension("late");
    let worker = base.with_extension("worker.sh");
    std::fs::write(
        &worker,
        format!(
            "trap 'sleep 30 & echo $! > {late}; sleep 2; exit 0' TERM\ntouch {ready}\nwhile :; do sleep 0.05; done\n",
            late = sh_quote(&late),
            ready = sh_quote(&ready),
        ),
    )
    .unwrap();
    let script = format!(
        "sh {} & trap '' TERM; while :; do sleep 0.05; done",
        sh_quote(&worker)
    );
    let mut command = run_on(&service, &[], &["sh", "-c", &script]);
    command.env("GPUDOG_TEST_HOLD_GRACE_MS", "4000");
    let started = std::time::Instant::now();
    let result = output(command).await;
    // A surviving `sleep 30` would hold the pipes for 30 s.
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "{}",
        result.stderr
    );
    assert!(
        ready.exists(),
        "the worker never started: {}",
        result.stderr
    );
    assert_eq!(result.code, Some(137), "{}", result.stderr);
    let late_pid: i32 = std::fs::read_to_string(&late)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    eventually(|| !is_running(late_pid)).await;
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;
    for file in [&ready, &late, &worker] {
        std::fs::remove_file(file).unwrap();
    }
}

#[tokio::test]
async fn a_longer_grace_than_the_default_is_not_honoured() {
    if runner_ignores(Signal::SIGTERM) {
        // `sleep` would inherit SIG_IGN and last the whole 30 s grace.
        return;
    }
    let service = start_holding_for(100);
    let mut command = run_on(&service, &[], &["sleep", "30"]);
    command.env("GPUDOG_TEST_HOLD_GRACE_MS", "3600000");
    let result = output(command).await;
    assert!(
        result.stderr.contains("(SIGKILL in 30s)"),
        "{}",
        result.stderr
    );
}

#[tokio::test]
async fn a_command_that_ends_before_its_hold_limit_is_left_alone() {
    let service = start_holding_for(60_000);
    let result = output(run_on(&service, &[], &["true"])).await;
    assert_eq!(result.code, Some(0), "{}", result.stderr);
    assert_eq!(
        result.stderr,
        format!(
            "gpudog: holding gpu(s) 0 ({}); hold limit 1m\n",
            support::uuid(0)
        )
    );
}

/// Reports no GPU process at all, so every holder's GPUs look idle.
struct NoGpuProcesses;

impl gpudog_daemon::gpu_processes::GpuProcessSource for NoGpuProcesses {
    fn processes(
        &self,
        _uuids: &[String],
    ) -> Result<Vec<gpudog_daemon::gpu_processes::GpuProcess>, gpudog_core::nvml::NvmlError> {
        Ok(vec![])
    }
}

/// A one-GPU daemon that observes no GPU process, reading the host's
/// `/proc` so that `gpudog run` is found as the holder, with an idle limit
/// of `idle_stop_ms`. Returns once the first observation has succeeded, so
/// a request is granted at once, or waits for an observation in progress.
async fn start_idle_for(idle_stop_ms: u64) -> Service {
    let config = ServiceConfig {
        socket_path: scratch_socket(),
        require_secure_directory: false,
        watch_unmanaged_ms: 20,
        idle_stop_ms,
        ..ServiceConfig::default()
    };
    let service = Service::start_with_observer(
        Arc::new(StaticInventory::new(vec![
            gpudog_daemon::gpu_inventory::GpuDevice {
                index: 0,
                nvml_index: 0,
                uuid: support::uuid(0),
                name: "mock device".into(),
            },
        ])),
        config,
        discard_log(),
        Arc::new(NoGpuProcesses),
        gpudog_daemon::gpu_processes::ProcFs::new("/proc"),
    )
    .unwrap();
    eventually(|| !service.with_scheduler(Scheduler::allocation_paused)).await;
    service
}

#[tokio::test]
async fn the_idle_limit_stops_a_command_that_leaves_its_gpus_idle() {
    if runner_ignores(Signal::SIGTERM) {
        return;
    }
    let service = start_idle_for(300).await;
    let started = std::time::Instant::now();
    let result = output(run_on(&service, &[], &["sleep", "30"])).await;
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(result.code, Some(143), "{}", result.stderr);
    assert!(
        result.stderr.contains(&format!(
            "gpudog: holding gpu(s) 0 ({}); idle limit 300ms\n",
            support::uuid(0)
        )),
        "{}",
        result.stderr
    );
    assert!(
        result.stderr.contains(
            "gpudog: the GPUs were idle for the idle limit of 300ms; stopping the command (SIGKILL in 30s)\n"
        ),
        "{}",
        result.stderr
    );
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;
}

#[tokio::test]
async fn a_command_that_ends_before_its_idle_limit_exits_and_frees_its_gpus() {
    let service = start_idle_for(60_000).await;
    let started = std::time::Instant::now();
    let result = output(run_on(&service, &[], &["true"])).await;
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(result.code, Some(0), "{}", result.stderr);
    assert!(
        result.stderr.ends_with(&format!(
            "gpudog: holding gpu(s) 0 ({}); idle limit 1m\n",
            support::uuid(0)
        )),
        "{}",
        result.stderr
    );
    eventually(|| service.with_scheduler(Scheduler::free_device_count) == 1).await;
}

#[tokio::test]
async fn the_hold_and_idle_limits_stop_the_command_only_once() {
    if runner_ignores(Signal::SIGTERM) {
        return;
    }
    let config = ServiceConfig {
        socket_path: scratch_socket(),
        require_secure_directory: false,
        watch_unmanaged_ms: 20,
        idle_stop_ms: 300,
        max_hold_ms: 300,
        ..ServiceConfig::default()
    };
    let service = Service::start_with_observer(
        Arc::new(StaticInventory::new(vec![
            gpudog_daemon::gpu_inventory::GpuDevice {
                index: 0,
                nvml_index: 0,
                uuid: support::uuid(0),
                name: "mock device".into(),
            },
        ])),
        config,
        discard_log(),
        Arc::new(NoGpuProcesses),
        gpudog_daemon::gpu_processes::ProcFs::new("/proc"),
    )
    .unwrap();
    eventually(|| !service.with_scheduler(Scheduler::allocation_paused)).await;
    let mut command = run_on(&service, &[], &["sleep", "30"]);
    command.env("GPUDOG_TEST_HOLD_GRACE_MS", "1000");
    let result = output(command).await;
    assert_eq!(result.code, Some(143), "{}", result.stderr);
    assert_eq!(
        result.stderr.matches("stopping the command").count(),
        1,
        "{}",
        result.stderr
    );
}

/// Runs a command that writes a marker, waits for the daemon to be gone and
/// then does `rest`, under a daemon that dies once the marker exists. The
/// daemon has a runtime of its own: shutting that down closes the granted
/// connection, as the end of the process would, which `Service::stop` does
/// not. The idle limit makes `gpudog run` read that connection.
async fn outlive_the_daemon(max_hold_ms: u64, rest: &str) -> Outcome {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let service = {
        let _inside = runtime.enter();
        start_holding_for(max_hold_ms)
    };
    let config = ServiceConfig {
        idle_stop_ms: 60_000,
        ..service.config()
    };
    service.reconfigure(&config, None).unwrap();
    let started = scratch_socket().with_extension("started");
    let gone = started.with_extension("gone");
    let script = format!(
        "touch {}; until [ -e {} ]; do sleep 0.01; done; {rest}",
        sh_quote(&started),
        sh_quote(&gone)
    );
    let running = tokio::spawn(output(run_on(&service, &[], &["sh", "-c", &script])));
    eventually(|| started.exists()).await;
    assert_eq!(service.active_connections(), 1);
    runtime.shutdown_background();
    eventually(|| service.active_connections() == 0).await;
    std::fs::write(&gone, "").unwrap();
    let outcome = running.await.unwrap();
    std::fs::remove_file(&started).unwrap();
    std::fs::remove_file(&gone).unwrap();
    outcome
}

#[tokio::test]
async fn a_command_outlives_the_daemon_and_keeps_its_status() {
    // Long enough for a wrong reaction to the closed connection to show.
    let outcome = outlive_the_daemon(0, "sleep 0.3; exit 7").await;
    assert_eq!(outcome.code, Some(7), "{}", outcome.stderr);
    assert_eq!(
        outcome.stderr,
        format!(
            "gpudog: holding gpu(s) 0 ({}); idle limit 1m\n",
            support::uuid(0)
        )
    );
}

#[tokio::test]
async fn the_hold_limit_still_applies_after_the_daemon_is_gone() {
    if runner_ignores(Signal::SIGTERM) {
        return;
    }
    let started = std::time::Instant::now();
    let outcome = outlive_the_daemon(2000, "exec sleep 30").await;
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(outcome.code, Some(143), "{}", outcome.stderr);
    assert!(
        outcome.stderr.contains("the hold limit of 2s has ended"),
        "{}",
        outcome.stderr
    );
}
