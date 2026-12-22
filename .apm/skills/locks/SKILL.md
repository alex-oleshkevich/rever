---
name: locks
description: How rever coordinates shared files and state across tasks and processes - file locks, mutexes, wait-then-adopt, cancel-safe writes. Use when two rever processes or two effects can touch the same file, cache, clone, token or setting, when adding a lock, try_lock or Mutex, or when reviewing cache, clone, settings or token code.
---

# Locks

rever and `rever-cli` can run at once (`rever.lock` stops a second rever), and inside one process
many effects run concurrently. Anything they share (the forge clone cache, the state files,
`settings.toml`, the fallback token file) follows one pattern. `update` owns `State` alone and
needs no lock.

## The pattern: wait, re-read, adopt or do

```rust
// rever-core/src/cache/clone.rs (shape of a shared fetch)
let seen = clone.head_of(&branch)?;               // what we saw
let _lock = lock_file(&clone.lock_path()).await?; // flock on <clone>.lock, in spawn_blocking
if clone.head_of(&branch)? != seen {
    return Ok(Fetched::Adopted);                  // another process fetched while we waited
}
clone.fetch(&branch).await?;                      // still under the lock
Ok(Fetched::Done)
```

1. **Remember what you saw** before taking the lock (a head sha, a file mtime, a cache row).
2. **Wait for the lock.** Block, never `try_lock`-and-skip: a skipper keeps stale state.
   Blocking happens in `spawn_blocking`.
3. **Re-read under the lock.** If it changed, another holder did the work: adopt and stop.
4. **Otherwise do the work and write** while holding the lock.

## Which lock

| Shared between | Use |
|---|---|
| processes | `flock` on a separate `<name>.lock` file next to the data; the OS drops it when a process dies, so no leases or stale-lock cleanup |
| effects in one process | `tokio::sync::Mutex` held across the await; re-check under the lock |
| both | the mutex outside, the file lock inside |
| `State` | no lock: the core loop owns it |

- Lock a separate `.lock` file, never the data file: data is replaced by rename, and a lock on the
  old inode protects nothing.
- State files: saves to one file queue on that file's mutex and write the newest state; `rever.lock`
  keeps a second rever process from writing at all.

## Rules

- **Check freshness under the lock, not before it.**
- **Never lose the only good copy.** Temp file with its final mode set at create (`0600` for the
  token fallback), fsync, rename. Refuse to replace good data with an empty or broken download.
- **Work that must finish survives a cancel.** If dropping the caller midway would lose state (a
  draft half-written to its state file, a comment posted but not recorded), run the critical section
  in its own `tokio::spawn` and await the handle.
- **No `std::sync::Mutex` across an `.await`.** No polling for a lock, except `Core::start`: it retries `rever.lock` for 1 s,
  while a rever that was just closed still shuts down.

## Tests

- Two holders are two `File` opens in one test process: `flock` conflicts across open file
  descriptions.
- Order a waiter without sleeps: hold the lock, spawn the waiter, `yield_now().await`, change the
  shared data, release, then assert the waiter adopted and made no request (a fake that counts
  calls).
- Mutation-check each guard: removing the lock, the re-read or the adopt branch must fail a test.
