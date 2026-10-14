(module
  (type $fd_write_t (func (param i32 i32 i32 i32) (result i32)))
  (type $proc_exit_t (func (param i32)))
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (type $fd_write_t)))
  (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (type $proc_exit_t)))
  (memory (export "memory") 40 40 shared)
  (func (export "_start")
    ;; Request one byte beyond the 2 MiB output cap without allocating a host copy.
    i32.const 64
    i32.const 128
    i32.store
    i32.const 64
    i32.const 4
    i32.add
    i32.const 2097153
    i32.store
    i32.const 1
    i32.const 64
    i32.const 1
    i32.const 100
    call $fd_write
    i32.eqz
    (if (then i32.const 21 call $proc_exit))
    i32.const 0
    call $proc_exit)
)
