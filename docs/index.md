---
hide:
  - navigation
  - toc
---

/// html | div.gd-hero

# GPUDog

An easy-to-use GPU lock for shared Linux machines
{ .gd-tagline }

Put `gpudog run` in front of your command. It waits for a free GPU, reserves
it for you and releases it when your command ends.

[Get started](getting-started.md){ .md-button .md-button--primary }
[Install](installation.md){ .md-button }

///

```shell-session
$ gpudog run -- python train.py
gpudog: holding gpu(s) 0 (GPU-8f6a1c2d-0000-1111-2222-333344445555)
```

## What it does

/// html | div.grid.cards

*   :lucide-lock: **Exclusive reservations**

    Reservations prevent cooperating users from accidentally sharing a GPU.
    Your command sees only the granted GPUs in `CUDA_VISIBLE_DEVICES`.

*   :lucide-list-ordered: **A queue, not a batch system**

    GPUDog is not a batch scheduler like Slurm: no submission scripts are
    required. If the GPUs are busy, your command waits its turn.

*   :lucide-recycle: **Nothing to clean up**

    The reservation lasts as long as your processes. After a crash or
    `SIGKILL`, the GPUs are released without extra cleanup.

*   :lucide-eye: **Aware of other processes**

    A GPU used by a process started outside GPUDog is not granted. If the
    daemon cannot check usage, it pauses new grants without stopping jobs.

///

!!! note "GPUDog relies on cooperation"
    It does not enforce GPU access restrictions. See
    [What GPUDog does not do](concepts.md#what-gpudog-does-not-do).

## How it fits together

*   `gpudogd`, the daemon, arbitrates exclusive reservations. Run one per
    machine, usually as a Docker container or a systemd service.
*   `gpudog`, the client, waits for a reservation, starts your command with
    the granted GPUs and keeps the reservation while it runs.

## Where to go next

/// html | div.grid.cards

*   :lucide-rocket: **[Getting started](getting-started.md)**

    Start the daemon and run a command.

*   :lucide-download: **[Installation](installation.md)**

    Docker, Debian package or source build.

*   :lucide-book-open: **[Concepts](concepts.md)**

    Reservations, the queue and limits.

*   :lucide-terminal: **[User guide](user-guide/run.md)**

    Client commands and options.

*   :lucide-server-cog: **[Administration](administration/daemon.md)**

    Run and configure the daemon.

*   :lucide-life-buoy: **[Troubleshooting](troubleshooting.md)**

    Errors and recovery.

*   :lucide-code: **[Developer guide](developer/building.md)**

    Cargo, tests and the protocol.

*   :lucide-list-checks: **[Quick reference](quickstart/environment.md)**

    Requirements, short guides and options.

///

## System requirements

*   Linux on x86-64, running natively: under WSL2 the daemon cannot see GPU
    processes (see [WSL2](administration/unmanaged-processes.md#wsl2)).
*   An NVIDIA driver, to reserve GPUs.
*   Docker with the NVIDIA Container Toolkit, for container deployment.

See [Build and runtime requirements](quickstart/environment.md) for the
libraries each command needs, glibc versions and container clients.
