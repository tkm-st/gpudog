# Changelog

Notable changes to GPUDog. Each release also has a Debian changelog entry in
`packaging/debian/changelog`.

## Compatibility

Releases before 1.0 make **no compatibility promise**. Any release may change
the wire protocol, the configuration file, command-line options, messages or
log lines. Every such change is listed in
[CHANGELOG.md](https://github.com/tkm-st/gpudog/blob/main/CHANGELOG.md)
under the release that makes it, and each release's notes include that
release's section.

*   Upgrade `gpudog` and `gpudogd` together, including client container
    images. A client and a daemon that speak different protocol versions
    refuse each other with `protocol version mismatch`: running jobs keep
    their GPUs, but new
    `gpudog` commands fail until both sides match.
*   Read the changelog before upgrading. Restarting the daemon ends every
    reservation and fails waiting requests; running commands keep running,
    but GPUs they are not using yet may then be given to others. See
    [Upgrading the package](https://github.com/tkm-st/gpudog/blob/main/docs/installation.md#upgrading-the-package)
    for when to restart.

## [0.0.3] - Unreleased

### Added

*   `allocation_order` in `config.toml`: the GPUs `gpudog run` without `-g`
    uses first when they are free, in that order, as `GPU-<uuid>` strings. Other GPUs
    follow by daemon GPU number, the order used until now and still the
    default. A request never waits for a listed GPU while another is free.
    A reload applies it to later grants and logs
    `configuration reloaded: allocation_order`. A UUID the daemon did not
    find at startup is skipped with the warning
    `allocation_order names GPU-..., which was not found when gpudogd started; ignoring it`;
    a malformed value stops startup, as for `devices`. See
    [Choosing which GPUs are used first](https://github.com/tkm-st/gpudog/blob/main/docs/administration/configuration.md#choosing-which-gpus-are-used-first).

### Changed

*   `gpudog run` refuses a word such as `-t5m` or `-n2` in place of `-t 5m`
    or `-n 2`, with exit status `2` and
    `error: write '-t 5m', not '-t5m' (to run a command of that name, put '--' before it)`.
    Before, it took the word for the command: it dropped the option, waited
    for a GPU and then failed to run `-t5m`.
*   After 50 requests from one user within 10 seconds, the daemon logs that
    user's further requests in those 10 seconds only if they are granted
    GPUs, and warns
    `made more than 50 requests in 10 seconds; this user's further requests are logged only if granted GPUs`. See
    [Repeated warnings](https://github.com/tkm-st/gpudog/blob/main/docs/administration/logging.md#repeated-warnings).
*   With `allocation_order` set, a job's GPUs are listed in that order: the
    first is its CUDA number `0`, and `holding gpu(s)`, `gpudog dash` and the
    daemon's log may show daemon GPU numbers such as `2,0`.
*   A `devices` list of more than 1024 entries is refused with
    `devices lists more than 1024 GPUs`.
*   The packaged `/etc/gpudog/config.toml` lists `allocation_order`,
    commented out. If you edited the file, the upgrade asks whether to keep
    it; keeping it (`N`) is safe. See
    [Debian package](https://github.com/tkm-st/gpudog/blob/main/docs/installation.md#debian-package).

### Fixed

*   `gpudog run` started with `SIGCHLD` ignored returns the command's exit
    status, instead of `cannot wait for the child` and status `1`. The
    command then starts with the default action for `SIGCHLD`.
*   With `require_secure_directory = false` or
    `--allow-insecure-socket-directory`, another user who could write to the
    socket directory could make a daemon run by root set `socket_mode` on
    any file, through a symlink. The daemon now changes only its own socket,
    and otherwise refuses to start with
    `cannot chmod <path>: it was replaced after bind`.
*   `gpudog dash` shows `unknown free` whenever it says that new grants are
    paused. Right after a reload, for example, it could show a number.
*   The daemon drops a client, and logs `handshake timed out`, when a denied
    reply, or a queued reply to a request that is still waiting, cannot be
    sent within `handshake_timeout_ms` because the client left earlier
    replies unread. Such a client could keep a connection
    slot for as long as it liked.
*   A video encoder or decoder that a GPU does not have no longer counts as
    100% busy when NVML reports it as not available. That could keep
    `idle_stop_ms` from stopping a job with an idle process on that GPU.
*   At a hold or idle limit, `gpudog run` also stops the command's
    descendants when the command or one of them has a name that is not UTF-8.
*   The log line for a protocol violation by a waiting client starts with
    `uid=... gid=... pid=... protocol violation:` like any other, instead of
    `protocol violation from a queued client:`. Transport errors of waiting
    clients are now logged too.
*   `gpudog health` exits with `0` when the daemon responds, even if its
    output is closed. It panicked with status `101`.
*   A client that does not read the daemon's replies can no longer keep its
    `granted gpus=`, `still holds its reservation after its hold limit` or
    `idle for` line out of the log.
*   An idle stop that the daemon logs as
    `could not ask the client to stop its command` is no longer sent later,
    when the client reads again. That could stop a job after all.
*   `gpudogd` refuses to start when it sees no GPU, with
    `cannot enumerate GPUs: no GPUs are visible in this CUDA environment`, so
    that systemd tries again. It started with 0 GPUs and refused every
    request until it was restarted.
*   A `gpudog` command refused because of a connection limit always prints
    the reason. It sometimes printed
    `cannot reach gpudogd at <path>: Broken pipe (os error 32)`.
*   With `idle_stop_ms`, setting the system clock back no longer makes busy
    GPUs look idle, which could stop their jobs.
*   Ctrl-C, Ctrl-\\ and closing the terminal also stop a command that moves to
    its own process group, such as `gpudog run -- timeout 2h python train.py`.
    It kept running, and kept its GPUs.
*   Closing the terminal also stops the command when `gpudog` is the terminal's
    first process, as with `ssh -t <host> gpudog run ...`. It kept running, and
    kept its GPUs. Use `nohup` to keep a job running.
*   With `idle_stop_ms`, work on a job's GPU by a process of another
    reservation that ends during a GPU observation no longer counts as idle
    time of the job.
*   A request with an `acquire` line in the log always gets a `denied:` or
    `released its reservation` line too. Sometimes it had neither, when its
    client disconnected just as it was granted, denied or timed out.

## [0.0.2] - 2026-12-06

### Added

*   `max_hold_ms` in `config.toml`: how long one request may hold its GPUs,
    counted from the grant. The default, `0`, means no limit. A reload
    applies it to later grants only. See
    [Hold limit](https://github.com/tkm-st/gpudog/blob/main/docs/administration/configuration.md#hold-limit) before
    setting it.
*   With a hold limit, `gpudog run` ends its `holding gpu(s)` line with
    `; hold limit <duration>`. When the limit ends it prints
    `the hold limit of <duration> has ended; stopping the command (SIGKILL in 30s)`,
    sends `SIGTERM` to the command and its descendants, and sends `SIGKILL`
    to those left 30 seconds later, printing
    `the command did not stop after SIGTERM; sent SIGKILL`.
*   The daemon's grant line ends with `hold_limit_ms=<ms>` when there is a
    limit, and a reservation still held when its limit ends is logged once:
    `still holds its reservation after its hold limit of <ms> ms; it is kept until the client closes it`.
    The daemon never revokes it.
*   `gpudog dash` shows a holder's hold limit in the `HELD` column, as
    `<held> / <limit>`.
*   `idle_stop_ms` and `idle_utilization_percent` in `config.toml`: how long
    a request's GPUs may stay idle, counted from the grant, and the highest
    GPU utilization that still counts as idle. `idle_stop_ms` defaults to
    `0`, never, and is otherwise at least `60000`; the threshold defaults to
    `0` and is at most `99`. A reload applies them to later grants only.
    An out-of-range `idle_stop_ms` is ignored with the warning
    `ignoring 'idle_stop_ms': must be 0 (off) or between 60000 and 4294967295`.
    Do not set it where NVML does not list the processes using a GPU (for
    example WSL2 without WSLg): every job would look idle and be stopped.
    See [Idle stop](https://github.com/tkm-st/gpudog/blob/main/docs/administration/configuration.md#idle-stop) before
    setting it.
*   With an idle limit, `gpudog run` ends its `holding gpu(s)` line with
    `; idle limit <duration>`. When the daemon finds the GPUs idle for that
    long, it prints
    `the GPUs were idle for the idle limit of <duration>; stopping the command (SIGKILL in 30s)`
    and stops the command as at the hold limit. If the command itself
    reads the connection to `gpudogd` that it inherits, `gpudog run` prints
    `unexpected data on the reservation's connection (does the command read it?); the idle limit is no longer watched`.
    `gpudog run` fails before starting the command with
    `cannot watch the reservation for an idle stop: ...` when it cannot
    watch for the daemon's idle stop, and with
    `cannot take ownership of the reservation: the daemon sent more data after the grant`
    when the daemon sends anything right after the grant.
*   The daemon's grant line ends with `idle_stop_ms=<ms>` when there is an
    idle limit. Reaching it is logged once:
    `idle for <ms> ms; asked the client to stop its command; the reservation is kept until the client closes it`,
    or, when the message cannot be sent, a warning
    `idle for <ms> ms; could not ask the client to stop its command (...); the reservation is kept until the client closes it`.
    With `idle_stop_ms` set and no GPU process observation, the daemon warns
    `idle_stop_ms has no effect: GPU processes are not observed, so no job is ever found idle`.
*   `gpudog dash` shows an `IDLE` column, `<idle> / <limit>`, while some
    holder has an idle limit.

### Changed

*   Wire protocol version 8. `granted` carries a `hold_limit_ms` and an
    `idle_limit_ms`, each `reservation` entry of `status_reply` carries
    `hold_limit_ms`, `idle_limit_ms` and `idle_ms`, and the new `idle_stop`
    message asks a holder to stop its command. Clients and daemons of
    earlier versions refuse each other with `protocol version mismatch`;
    upgrade both.
*   The packaged `/etc/gpudog/config.toml` lists the three new settings,
    commented out. If you edited the file, the upgrade asks whether to keep
    it; keeping it (`N`) is safe, as every new setting is off by default,
    and saves the package's version as `config.toml.dpkg-dist`.
    Unattended upgrades of an edited file need
    `-o Dpkg::Options::=--force-confold`; see
    [Debian package](https://github.com/tkm-st/gpudog/blob/main/docs/installation.md#debian-package).

## [0.0.1] - 2026-11-15

First release.

### Added

*   `gpudogd`, a daemon that hands out exclusive GPU reservations to local
    users over a Unix socket, identifies users through the kernel, and keeps
    a queue with per-user limits on connections, held GPUs and waiting
    requests. The daemon orders the queue itself: users who use fewer GPUs
    are served first, and a waiting request holds up only requests that
    need the GPUs it is waiting for. There is no client-chosen priority.
*   `gpudog run`, which reserves GPUs by count (`-n`) or by CUDA number or
    UUID (`-g`), with a queue timeout (`-t`). It sets
    `CUDA_VISIBLE_DEVICES` to the reserved UUIDs and holds the reservation
    while the command, or anything it starts that keeps the connection
    open, runs.
*   `gpudog health`, which checks that the daemon answers, and
    `gpudog dash`, a terminal view of reservations, waiting requests and
    observed GPU processes.
*   Daemon logs on standard error, which systemd sends to the journal. A
    warning or error that a client can cause repeatedly, such as going over its
    connection limit, is logged at most once every 10 seconds per user. A
    missing default configuration file is logged as a warning.
*   A missing socket directory is created at startup with mode `0755`
    (only the directory that holds the socket, not its parents) and logged
    as `created socket directory <path>`. Under a parent that fails the
    socket-directory check, the umask decides the mode and a warning is
    logged.
*   GPU process observation: a GPU observed in use is not granted until it
    is idle, whoever started the process, and failed observations pause new
    grants without stopping running jobs. The daemon reads from
    `/proc` only the processes it needs to observe GPU usage, and logs when
    a job has too many processes to follow or the kernel does not list
    child processes.
*   `/etc/gpudog/config.toml`. `SIGHUP` (`systemctl reload gpudogd`)
    reloads every setting except the three socket settings.
*   A Debian package with a systemd unit and a commented configuration
    template, a release tarball for x86-64 Linux with glibc 2.28 or later,
    and a Dockerfile for the daemon and for client images. Container images
    are not published.
*   Wire protocol version 6. Earlier versions were used only by development
    builds.

### Known limitations

*   GPUDog coordinates users who agree to cooperate; it is not access
    control. A process can ignore `CUDA_VISIBLE_DEVICES`, and processes
    started without `gpudog run` are observed but not stopped.
*   The daemon measures `gpudog run -t`. If the daemon stops responding
    after a request is queued, `gpudog run` keeps waiting until it is
    interrupted.
*   GPUs are reserved whole. MIG instances and GPUs with MIG enabled are
    refused.
*   Clients must run on the same host as the daemon. Separate-container
    clients need host user and group IDs (no user namespace remapping).
*   The daemon runs as root, and by default every local user can connect to
    its socket; it tells users apart by their kernel user ID. See
    [Socket permissions](https://github.com/tkm-st/gpudog/blob/main/docs/administration/configuration.md#socket-permissions).
*   Per-user limits and the queue order count each uid separately, and any
    uid may connect. One person with subordinate uids, as rootless
    containers use, can act as several users. See
    [Untrusted input](https://github.com/tkm-st/gpudog/blob/main/docs/administration/security.md#untrusted-input).
*   Restarting the daemon ends every reservation, and the new daemon can
    hand a reserved GPU that is not in use yet to someone else. A package
    upgrade therefore does not restart a running daemon.
*   A GPU added or made visible after the daemon started is used only after
    a restart.
*   Release artifacts are built for x86-64 Linux only. CI and the release
    workflow run on machines without GPUs, with test doubles for the NVIDIA
    driver; neither checks behaviour on real GPUs.
*   The release artifacts are checksummed but not signed. There are no man
    pages; use `--help` and the documentation.
*   The licenses of the Rust crates built into the binaries are in
    `THIRD-PARTY-LICENSES`, in the release tarball and in the release
    Debian package. Debian packages built from source with `cargo deb` and
    images built from the Dockerfile do not include it.
