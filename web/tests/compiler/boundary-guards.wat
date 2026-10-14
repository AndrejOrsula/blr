(module
  (type $path_open_t (func (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
  (type $set_size_t (func (param i32 i64) (result i32)))
  (type $proc_exit_t (func (param i32)))
  (import "wasi_snapshot_preview1" "path_open" (func $path_open (type $path_open_t)))
  (import "wasi_snapshot_preview1" "fd_filestat_set_size" (func $set_size (type $set_size_t)))
  (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (type $proc_exit_t)))
  (memory (export "memory") 48 48 shared)
  (data (i32.const 100) "sysroot/existing.rlib")
  (data (i32.const 160) "sysroot/new.rlib")
  (data (i32.const 220) "target/out")
  (func $fail (param $code i32)
    local.get $code
    call $proc_exit)
  (func (export "_start") (local $fd i32) (local $errno i32)
    ;; Existing immutable sysroot file must reject write rights.
    i32.const 3 i32.const 0 i32.const 100 i32.const 21 i32.const 0
    i64.const 64 i64.const 0 i32.const 0 i32.const 500
    call $path_open
    i32.eqz
    (if (then i32.const 11 call $fail))
    ;; Creating a new file in the sysroot must also fail.
    i32.const 3 i32.const 0 i32.const 160 i32.const 16 i32.const 1
    i64.const 64 i64.const 0 i32.const 0 i32.const 500
    call $path_open
    i32.eqz
    (if (then i32.const 12 call $fail))
    ;; A writable target file can be created, but oversized growth is rejected.
    i32.const 3 i32.const 0 i32.const 220 i32.const 10 i32.const 1
    i64.const 64 i64.const 0 i32.const 0 i32.const 500
    call $path_open
    local.tee $errno
    i32.eqz
    i32.eqz
    (if (then i32.const 13 call $fail))
    i32.const 500
    i32.load
    local.set $fd
    local.get $fd
    i64.const 268435457
    call $set_size
    i32.eqz
    (if (then i32.const 14 call $fail))
    ;; A hostile path length is rejected before decoding or copying it.
    i32.const 3 i32.const 0 i32.const 1000 i32.const 4097 i32.const 0
    i64.const 0 i64.const 0 i32.const 0 i32.const 500
    call $path_open
    i32.eqz
    (if (then i32.const 15 call $fail))
    i32.const 0
    call $proc_exit)
)
