<div align="center">

# RUST-OS

A preemptive x86_64 kernel written from scratch in Rust. It boots into a Unix-like shell that runs in
user mode (ring 3), loads C programs from an ext2 disk and serves them through Linux-style system calls.
I wrote it to learn how an operating system works, so every subsystem is tested in a real QEMU boot.

<p>
  <a href="https://github.com/zelencik-m/RUST-OS/actions/workflows/ci.yml"><img src="https://github.com/zelencik-m/RUST-OS/actions/workflows/ci.yml/badge.svg" alt="kernel-tests"></a>
  <img src="https://img.shields.io/badge/rust-nightly-orange?logo=rust" alt="Rust nightly">
  <img src="https://img.shields.io/badge/target-x86__64%20bare%20metal-blue" alt="Target">
  <img src="https://img.shields.io/badge/no__std-✓-success" alt="no_std">
  <img src="https://img.shields.io/badge/tests-105%20in%20QEMU-brightgreen" alt="Tests">
</p>

<img src="docs/media/demo.gif" alt="RUST-OS booting into its shell and running commands" width="720">

<sub>Recorded live from QEMU: the boot screen, then a shell session that creates directories, runs a program from
<code>/bin</code> with arguments, shows an error, and stops a running program with Ctrl-C.</sub>

</div>

---

## Highlights

- **Boots to a shell in about 3 s in QEMU:** the kernel itself is ready in under 0.1 s. The biggest part of the rest
  is writing the 4 built-in programs (~70 KB) to the ext2 disk over ATA PIO, which takes 1.6 s.
- **Real user mode:** every program runs in ring 3 in its own address space, with NX pages, a guard page under its
  stack, and an `int 0x80` interface that checks every pointer it is given.
- **23 system calls,** 19 of them with Linux numbers and register conventions, so the C programs read like ordinary POSIX code.
- **A read/write ext2 driver** that `e2fsck` accepts, on top of a VFS with an in-memory RamFs and console devices.
- **Safe Ctrl-C:** a process is only killed at a safe point, so it never dies holding a lock or a reference.
- **Tested from both sides:** 18 test kernels (105 test cases) boot in QEMU, and 11 C programs test the kernel
  from ring 3, including the shell driven by simulated key presses. All of them run in GitHub Actions on every push.

<p align="center">
<sub>~11,600 lines of kernel Rust · ~4,500 lines of tests · ~3,000 lines of C userland</sub>
</p>

---

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/media/boot-screen.png" alt="Boot screen"></td>
    <td width="50%"><img src="docs/media/shell-session.png" alt="Shell session"></td>
  </tr>
  <tr>
    <td align="center"><b>Boot screen:</b> each init step as it finishes, while a second thread installs the programs</td>
    <td align="center"><b>Shell:</b> filesystem commands, a program with arguments, an error, and Ctrl-C</td>
  </tr>
  <tr>
    <td colspan="2"><img src="docs/media/shell-help.png" alt="Shell help screen with status bar"></td>
  </tr>
  <tr>
    <td colspan="2" align="center"><b>Built-in help:</b> the status bar on the top row shows the process count and uptime, redrawn by its own kernel thread</td>
  </tr>
</table>

---

## Architecture

<p align="center">
  <img src="docs/media/architecture.svg" alt="Architecture diagram: user programs and ulib in ring 3, system calls into the kernel's process, memory and filesystem layers, and the drivers below them" width="100%">
</p>

The kernel is a single `no_std` crate (`src/lib.rs`), booted by the
[`bootloader`](https://github.com/rust-osdev/bootloader) crate and run in QEMU with
[`bootimage`](https://github.com/rust-osdev/bootimage). User programs reach the kernel only through
`int 0x80`, and each process runs in its own address space.

---

## How it works

### Boot

The fast part of the boot runs with interrupts off. The slow part (the disk) runs in a kernel thread with
interrupts on, while a second thread keeps the boot screen up to date, so the screen never freezes.

| Step | What happens | Time |
|---|---|---:|
| **CPU tables** | GDT, TSS with a separate double-fault stack, IDT | |
| **Interrupts** | 8259 PIC remapped to vectors 32–47, timer and keyboard IRQs | |
| **No-execute pages** | `EFER.NXE` set | |
| **Memory** | frame allocator from the bootloader's memory map, 4-level paging | |
| **Kernel heap** | 10 MiB buddy allocator at `0xFFFF_9000_0000_0000` | |
| **Scheduler** | kernel process, idle thread, preemption on | < 0.1 s |
| **Root filesystem** | ext2 mounted from the secondary ATA disk | < 1 ms |
| **Programs** | `sh`, `hello`, `thread_b`, `thread_c` written to `/bin` | 1.6 s |

<sub>Times from the kernel log of a QEMU boot. The timer ticks every 55 ms, so the first six steps finish within one tick.</sub>

The kernel log goes to the serial port, with a timestamp and a level on every line:

```text
[   0.000] INFO  boot_screen: Memory: 119 MiB usable, 4-level paging
[   0.000] INFO  boot_screen: Kernel heap: 10 MiB buddy allocator
[   0.000] INFO  boot_screen: Scheduler: kernel process, idle thread, preemption
[   0.109] INFO  fs::ext2: mounted: 1024-byte blocks, 32768 blocks, 8192 inodes, 4 groups
[   0.109] INFO  boot_screen: Root filesystem: ext2 on ATA disk, 32 MiB, 1 KiB blocks (0 ms)
[   1.757] INFO  boot_screen: Programs: 4 installed in /bin (1595 ms)
[   3.020] INFO  kernel: started /bin/sh as PID(1)
```

### Processes, threads and scheduling

| | Process | Thread |
|---|---|---|
| **Owns** | address space, file descriptors (up to 256), working directory, children | kernel stack (16 KiB), saved CPU context, user stack |
| **Identified by** | PID, reused after it is freed | TID, reused after it is freed |
| **Created by** | `spawn(path, argv)` | the kernel, when the process starts |
| **Ends with** | an exit code, kept in a zombie until the parent's `wait4` | its process, or a fatal CPU exception |

- **Preemption:** the PIT ticks at 18.2 Hz and a thread runs for at most 2 ticks (~110 ms). The context switch saves the
  callee-saved registers and `rflags` in a small assembly routine, and switches `CR3` only when the next thread belongs to another process.
- **Sleeping and blocking:** `sleep(ticks)` uses a min-heap of deadlines. `WaitQueue::wait_until(condition)` checks the
  condition and goes to sleep with interrupts off, so a wakeup can't be lost between the two.
- **Locks:** always taken in one order (TTY → SCHEDULER → PROCESS_MANAGER → MEMORY_MANAGER). An `IrqSafeMutex` keeps
  interrupts off while it is held, so an interrupt handler can't deadlock on it.
- **Cleanup:** threads that exit are freed later by a reaper, never by themselves, because a thread can't free the stack it is running on.

### Memory

| Region | Address | Notes |
|---|---|---|
| **User space** | `0x7F80_0000_0000` – `0x7FFF_FFFF_F000` | P4 slot 255, private to each process |
| **Heap (`brk`)** | from `0x7F80_0000_0000` | grows up, with 1 MiB before the program image |
| **Program image** | from `0x7F80_0010_0000` | ELF segments mapped with only the permissions they ask for |
| **`mmap`** | the first free gap from the bottom | `munmap` gives the pages back |
| **User stack** | top of user space | 64 KiB, with a guard page below it |
| **Kernel heap** | `0xFFFF_9000_0000_0000` | 10 MiB buddy allocator, mapped in every address space |

- **Demand paging:** each address space keeps a list of VMAs (code, data, heap, stack, mmap, guard), and pages are only mapped on their first fault.
- **Faults:** a fault on a guard page is reported as a stack overflow. A fault outside every VMA kills the process with
  exit code 139 instead of taking the kernel down, while a fault in kernel code still panics.
- **Allocators:** the frame allocator can free frames, and bump and fixed-size-block heap allocators are implemented next to the buddy allocator.

### System calls

Syscalls use `int 0x80` with the Linux x86_64 register convention. Every pointer is checked to be canonical and inside
the user range before the kernel copies from or to it, and errors come back as `-errno`.

<details>
<summary><b>All 23 system calls</b></summary>

| # | Name | # | Name | # | Name |
|---:|---|---:|---|---:|---|
| 0 | `read` | 24 | `sched_yield` | 84 | `rmdir` |
| 1 | `write` | 39 | `getpid` | 87 | `unlink` |
| 2 | `open` | 60 | `exit` | 186 | `gettid` |
| 3 | `close` | 61 | `wait4` | 217 | `getdents64` |
| 8 | `lseek` | 79 | `getcwd` | 1000 | `sleep_ticks` |
| 9 | `mmap` | 80 | `chdir` | 1001 | `tty_mode` |
| 11 | `munmap` | 83 | `mkdir` | 1002 | `spawn` |
| 12 | `brk` | | | 1003 | `tty_foreground` |

Numbers 1000 and up are this kernel's own. The C side gets every number from `syscall_numbers.h`, which `build.rs`
generates from `src/syscall/numbers.rs`, so the two can't drift apart.

</details>

### Ctrl-C

1. The keyboard interrupt sees Ctrl-C in cooked mode and marks the TTY's foreground process as killed. It does nothing else.
2. The process notices at its next safe point: the end of a syscall, or a timer tick that interrupted user code.
3. It exits with code 130, and blocking calls return `EINTR`. The shell then prints `[exit 130: interrupted]`.

### Storage

- **VFS:** path resolution with `.` and `..`, a working directory per process, and file descriptors with offsets.
  A child shares stdin, stdout and stderr with its parent, including their offsets. Devices (the console) are inodes too.
- **ext2:** reads and writes through direct and indirect blocks, creates and deletes files and directories, and keeps the
  superblock, block group descriptors and bitmaps up to date. A test checks that the free block and inode counts return to their original values after every operation.
- **ATA PIO driver** for the secondary IDE disk. At every boot the kernel installs its built-in programs into `/bin`, so programs are loaded from the disk, not from memory.

### Console

- **TTY:** cooked mode (line editing, echo, `^C`, `^D` for end of file) and raw mode (arrow keys arrive as `ESC [ A`…).
  It uses fixed-size ring buffers, so the keyboard interrupt never allocates.
- **VGA text terminal:** scrolling, `\r`, `\b`, `\t`, form feed, ANSI colors and cursor movement, and UTF-8 → CP437 translation.
- **Colors:** the 16 VGA colors are reprogrammed through the DAC (`src/theme.rs`) to a muted, high-contrast palette.

---

## Testing

Each file in `tests/` is its own `no_std` test kernel. It boots in QEMU, runs its `#[test_case]`s, reports the
results over serial and exits QEMU through the `isa-debug-exit` device.

| Area | Suites |
|---|---|
| Memory | `heap`, `buddy_allocator`, `frame_allocator`, `memory`, `uaccess`, `kernel_fault` |
| Scheduling & processes | `scheduler_stress`, `sleep_lock`, `process_lifecycle`, `initial_stack` |
| Filesystems | `filesystem` (RamFs), `ext2` (real disk), `install` |
| Terminal | `tty`, `tty_blocking` |
| Userspace | `userspace`, `elf_images`, `basic_boot` |

The **`userspace`** suite runs 11 C programs in ring 3 under the real ELF loader and scheduler. They test syscalls,
NX, ring-3 exceptions, the VFS, `spawn`/`wait4`, Ctrl-C, `printf`, and the shell itself, both from a script and by
typing keys including arrow keys.

```text
$ cargo test --test process_lifecycle
┌─ Test suite: process_lifecycle
│  Running 12 tests
├──────────────────────────────────────────────────────────────────────────
│  [PASS] process_lifecycle::spawn_process_sets_links_cwd_stdio_and_argv
│  [PASS] process_lifecycle::exit_codes_reach_wait_child
│  [PASS] process_lifecycle::zombie_is_kept_until_collected
│  [PASS] process_lifecycle::orphans_are_reparented_to_the_kernel
│  [PASS] process_lifecycle::ctrl_c_kills_the_foreground_child
│  [PASS] process_lifecycle::kill_interrupts_wait4
│  ...
└─ Result: PASS — 12 passed; 0 failed; 12 total
```

```bash
cargo test                      # all suites (each one boots its own QEMU)
cargo test --test userspace     # a single suite
```

---

## Getting started

**Requirements:** the nightly Rust toolchain pinned in `rust-toolchain.toml` (installed automatically by `rustup`),
QEMU, Clang (to compile the C programs) and `bootimage`.

```bash
# macOS:   brew install qemu llvm
# Ubuntu:  sudo apt install qemu-system-x86 clang
cargo install bootimage

git clone https://github.com/zelencik-m/RUST-OS.git
cd RUST-OS
cargo run        # boots the kernel in QEMU and drops you into /bin/sh
```

Type `help` in the shell to list the commands. The root filesystem is a copy of `ext2.img`
(`target/ext2-disk.img`), so files you create are still there after a reboot. Delete that file to start from a clean disk.

<details>
<summary><b>Shell commands</b></summary>

| Command | What it does |
|---|---|
| `cd [dir]` | change directory (default `/`) |
| `pwd` | print the working directory |
| `ls [path]` | list a directory |
| `mkdir <dir>...` / `rmdir <dir>...` | create directories / remove empty ones |
| `rm [-r] <path>...` | remove files (`-r`: directories too) |
| `touch <file>...` | create empty files |
| `cat <file>...` | print files |
| `echo [text]...` | print the arguments |
| `clear` | clear the screen (also Ctrl-L) |
| `help` | show the help |
| `exit [status]` | leave the shell (a kernel thread starts a new one) |
| `NAME [args]` | run `/bin/NAME`; a name with a `/` runs that file |

The line editor supports ←/→ to move the cursor and ↑/↓ for history. Quoted arguments and `#` comments work,
and when stdin is a file the shell runs it as a script.

</details>

<details>
<summary><b>Writing your own program</b></summary>

```c
#include "ulib.h"

int main(int argc, char **argv) {
    printf("hello: argc=%d", argc);
    for (int i = 1; i < argc; i++) printf(" %s", argv[i]);
    printf("\n");
    return 0;
}
```

Add the file to `PROGRAMS` in `build.rs` and embed it in `src/main.rs`. The kernel installs it into
`/bin` at boot, and you can run it from the shell by name. `ulib` provides `crt0` (`_start` → `main` → `exit`),
syscall wrappers that return `-errno`, `string.h` and `mem*` functions, and a `printf` family with widths, padding and 64-bit values.

</details>

---

## Project layout

```
.
├── src/                    the kernel (a single no_std crate)
│   ├── main.rs             entry point: boot screen, /bin install, shell supervisor
│   ├── lib.rs              kernel initialization shared by the binary and the tests
│   ├── interrupts/         GDT, TSS, IDT, 8259 PIC, exception and IRQ handlers
│   ├── memory/             paging, frame allocator, address spaces and VMAs
│   │   ├── allocator/      buddy, bump and fixed-size-block heap allocators
│   │   └── memory_manager/ mmap/brk, page-fault handling, address-space lifecycle
│   ├── process/            processes, threads, ELF loader, argc/argv initial stack
│   │   └── process_manager/ spawn, wait4, exit, kill, context switching
│   ├── scheduler/          round-robin scheduler, sleep heap, wait queues
│   ├── syscall/            int 0x80 entry stub, dispatch, user memory access, errno codes
│   ├── fs/                 VFS, paths, file descriptors, RamFs, console device
│   │   └── ext2/           ext2 driver and on-disk structures (ATA PIO in fs/ata_pio.rs)
│   ├── tty.rs              line discipline: cooked/raw modes, echo, Ctrl-C
│   ├── keyboard.rs         PS/2 scancode decoding
│   ├── vga_buffer.rs       VGA text terminal: scrolling, ANSI, UTF-8 → CP437
│   ├── boot_screen.rs      boot screen: step log and progress bar
│   ├── status_bar.rs       status bar on the top row
│   ├── theme.rs            the 16 console colors
│   ├── programs.rs         installs and loads programs in /bin
│   ├── sync.rs             IrqSafeMutex
│   ├── serial.rs, debug/   serial output and the leveled kernel log
│   └── task/               async executor from the early tutorial chapters
├── user_programs/          C programs installed into /bin
│   ├── sh.c                the shell
│   ├── hello.c, thread_*.c demo programs
│   ├── ulib/               crt0, syscall wrappers, string functions, printf
│   └── linker.ld           links programs at the user-space load address
├── tests/                  18 test kernels, each booted in its own QEMU
│   ├── support/            shared test runner and helpers
│   └── user_programs/      C programs that test the kernel from ring 3
├── build.rs                compiles the C programs with clang, generates syscall_numbers.h
├── scripts/qemu-runner.sh  cargo runner: gives QEMU a working copy of the disk image
├── ext2.img                32 MiB root filesystem image
├── x86_64-blog_os.json     custom bare-metal target
└── .github/workflows/      CI: runs every test suite in QEMU
```

---

## Design decisions and lessons learned

#### Killing a process only at safe points

> **Problem:** if Ctrl-C ended a process in the middle of a syscall, it could leave a lock held or an `Arc` reference that is never dropped.
>
> **Fix:** the interrupt only marks the process, and the process exits by itself at a known safe point.
>
> **Result:** nothing is left half-done when a process dies. It is also close to how Linux delivers signals.

#### No allocation in interrupt handlers

> **Problem:** an interrupt can arrive while the heap lock is held, so allocating inside a handler can deadlock.
>
> **Fix:** the keyboard path only uses fixed-size ring buffers, and the run queue reserves its capacity at boot.
>
> **Result:** no handler allocates. The heap lock is still made safe to take with interrupts off, because the timer's reaper frees memory.

#### Large kernel state in `static`s, built with `const fn`

> **Problem:** kernel stacks are 16 KiB with no guard page. Building large structures on the stack (as `lazy_static` does) can overflow it without any error.
>
> **Fix:** large state, like the TTY's line discipline and the boot screen's step log, lives in `static`s with `const fn` constructors, so it never passes through the stack.

#### ext2 compatibility

> **Problem:** deleting an inode with a small `dtime` value made `e2fsck` treat it as a link in the ext3 orphan list and report the disk as corrupt.
>
> **Fix:** deleted inodes get a `dtime` that looks like a real timestamp. There is no RTC yet, so it is a fixed date.
>
> **Lesson:** checking the driver with the real Linux tools caught a bug my own tests had missed.

#### Testing from user mode

Many bugs only appeared when a real ring-3 program used the syscalls, so most features have both a kernel-level test and a C test.

## Limitations and future work

- **One CPU only.** There is no SMP support, and the locking relies on turning interrupts off.
- **No `fork`/`exec`, pipes or signal handlers.** Programs start with `spawn`, Ctrl-C is the only signal, and the shell has no pipes or redirection.
- **The disk is slow:** the ATA driver polls without DMA or interrupts, and there is no block cache.
- **No real-time clock,** so ext2 timestamps are a fixed date.
- **BIOS and VGA text mode only:** no UEFI boot and no framebuffer graphics.

## Acknowledgements

The early boot code (VGA output, interrupts, paging and heap setup) follows Philipp Oppermann's
[*Writing an OS in Rust*](https://os.phil-opp.com/). Everything after that series was designed and written for
this project: processes, threads, scheduling, user mode, syscalls, the VFS, ext2, the TTY, the libc, the shell and the UI.
