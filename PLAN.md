# Plan: wasm core with host-supplied git

Goal: ship WASI targets so atypical runs across ecosystems (native, Node,
Python) from one `.wasm`.

Part 1 is the plan as handed off. Part 2 is the plan as revised after auditing
the repo and testing the toolchain, and it wins where the two disagree.

## Part 1: initial plan

### The problem

- WASI has no subprocess support, so the core can't shell out to `git`.
- `--from` / `--to` / `--last` range linting needs commit data from git.
- Embedding gix was tried and roughly doubled the CLI binary size.
- Direction chosen: don't embed git access in the core. The host supplies git
  data.

### Architecture

1. Pure core library: messages in, diagnostics out, no I/O assumptions about
   git.
2. Flag parsing lives in the wasm, always, so behavior is the same in every
   host.
3. Hosts supply git data by piping commit messages in (stdin) or through a
   WIT-defined import. Node: jco with `child_process`. Python: wasmtime-py with
   `subprocess`. Native: `std::process::Command`.
4. One WIT world, one `.wasm`. Without a git import, a stub returns an
   "unavailable" error for range flags.
5. Exit codes are mapped by the host. The core returns an `outcome` enum:
   `clean`, `violations`, `usage-error`, `unavailable`, `internal-error`. Each
   wrapper maps it, loosely following ESLint: 0 clean, 1 violations, 2
   usage/internal.

### Order

1. Audit the crate layout and git invocation paths.
2. Extract the pure core.
3. Define the WIT interface and the "unavailable" stub.
4. Native host with `Command`, matching the current CLI.
5. Build the WASI target and run `wasm-opt -Oz`.
6. Node host via jco and `child_process`.
7. Python host via wasmtime-py and `subprocess`.
8. Exit-code mapping in each wrapper, with tests per `outcome` variant.
9. Benchmarks: hyperfine native vs Node, `performance.now()` splits in the Node
   host, small and large ranges, `.wasm` size raw and gzipped.

### Out of scope

- Changelogs compose with git-cliff through `--from-context`.
- Footer/trailer support stays on the roadmap.

## Part 2: revised plan

### Decisions

- **Branch:** create `ref/wasm` from `main`. Nothing from `ref/gix` carries
  over.
- **gix:** dropped. Native keeps `Command`, which `main` already does.
- **WASI target:** `wasm32-wasip3`, the latest WASI.
- **WIT git import:** a thin `run-git`. Hosts only spawn git. The merge-base
  check, `--end-of-options`, record parsing, lossy decoding and error text stay
  in Rust, once. The error enum needs to be more precise than a bare
  `unavailable`.
- **Exit codes:** follow the handoff: 0 clean, 1 violations, 2 usage and
  internal. This changes a contract, so AGENTS.md, `after_help` and the tests
  pinned in `tests/cli.rs` change on purpose (`unknown_revision_fails`,
  `invalid_config_fails`, `unreadable_file_fails`,
  `range_without_merge_base_fails`, among others).

### Starting point for the WIT import

```wit
interface git {
  record output {
    code: option<s32>,
    stdout: list<u8>,
    stderr: list<u8>,
  }

  run: func(args: list<string>) -> result<output, git-error>;
}
```

`git-error` is still to be defined, see open questions.

### Corrections to the initial plan

- `sha1-checked` isn't in the `ref/gix` lockfile. `gix-hash` 0.28.1 uses
  `sha1dc`. gix took the lockfile from 131 to 221 packages. The binary size and
  read-path questions were never measured, and no longer matter.
- `wasm-opt -Oz` can't run on the output. `wasm32-wasip3` produces a component
  and Binaryen 133 rejects components. It would have to run on the core module
  before the component is produced, which is untried.
- The handoff never covered config. See the config section below.

### Work the plan didn't list

- Move `lint`, `message_header`, `recorded_header` and the ariadne reporting
  out of `main.rs` into the library.
- Replace `Args::parse` with `try_parse`, since `parse` exits the process and
  can't return `usage-error`.
- Define a framing format if stdin is to carry more than one message.
- AGENTS.md says features are never `cfg`-gated, so anything needing a gate has
  to respect or change that.
- `anyhow` stays in the binary, so the core needs library error enums.

### Toolchain status (2026-12-09)

Tested with `commit-lint` from `main`, unchanged, fat LTO.

| Piece                   | Status                                              |
| ----------------------- | --------------------------------------------------- |
| rustc nightly           | 1.102.0-nightly (2026-12-08) builds `wasm32-wasip3` |
| jco 1.43.0, shim 0.15.0 | Runs, see Node below                                |
| wasmtime-py 51.0.0      | Fails linking `get-environment`, P2 only            |
| `wasm-opt` 133          | Rejects components                                  |
| `wasm-tools`, `wac`     | Not installed, `wac` untested on P3                 |
| Wasmtime CLI            | Not installed, last tested 50.0.1 on 2026-11-01     |

Size with fat LTO: 910.6K raw.

Not re-tested under Wasmtime. On 2026-11-01 with 50.0.1, stdin linting,
`--config`, upward discovery, relative `extends` and the exit codes worked with
`--dir` preopens, and `--last` failed with `operation not supported on this
platform`.

### Blockers

**Node.** The fat LTO trap is gone: the
[repro](https://github.com/ryansuhartanto/jco-wasip3) runs to completion. A
command component can only exit ok or err under WASI, so every nonzero exit
reached Node as 1. `atypical-commit-wasm` exports `run` returning `outcome`
instead, and imports `atypical:commit/git`.

Tested with `jco transpile --map "atypical:commit/git=./git.mjs"` and a host
calling `run` after `_setPreopens({ "/": "/" })`: clean, violations, usage
errors, git errors and `unavailable` (git not on `PATH`) all map to the right
exit code, `--version` and clap errors print, and stdin linting works. What's
left:

- The P3 shim preopens nothing by default, so the host has to call
  `_setPreopens` from `@bytecodealliance/preview3-shim/filesystem`.
- Relative paths and upward discovery still fail with `No such file or
  directory`, also with a `"."` preopen added or `_setCwd` from `/cli`. Not
  located. An absolute `--config` works.
- The Node host isn't in the repo yet: its packaging is still an open question.
- Node 24+ may be needed, while `npm/package.json` says `>=18`. This comes from
  one third-party report.
- `wasmtime run` can't run the component as a command anymore. It needs
  `--invoke` and a git import, or a stub composed in with `wac`. Untested.

**Python.** wasmtime-py 51.0.0 only has `add_wasip2`, and
[issue #333](https://github.com/bytecodealliance/wasmtime-py/issues/333) on
async component support is still open.

### Config

`atypical-config` reads through `std::fs`, resolves `npm:` with `oxc_resolver`
and searches upward from the working directory. The core loads config before
it touches git, and that order must hold: no `[commit]` section never runs git.

Proposed, not decided:

- `atypical-commit` does no file I/O for config. After parsing flags it calls an
  import like
  `load-config: func(path: option<string>) -> result<option<string>, config-error>`
  that returns resolved TOML.
- `atypical-config` exports that function, is the only part needing
  `wasi:filesystem`, and gains a `[[bin]]` printing resolved TOML.
- The two components are composed at build time with `wac`, so one `.wasm`
  still ships. An embedder holding config can use the uncomposed core.

Known costs:

- CLI hosts effectively have to preopen `/`, because the upward search,
  absolute `extends` and `node_modules` can sit outside the working directory.
- `atypical-config | commit-lint` can't work as written, because stdin carries
  the commit message. It needs `--config-file=/dev/fd/3` or similar.

The alternative needs no split: Rust keeps doing discovery and `extends` over
WASI filesystem access, which already works under Wasmtime.

### Revised order

1. Create `ref/wasm` from `main`.
2. Extract the pure core and move `lint` and reporting into the library. Use
   `try_parse`, and return `outcome`.
3. Apply the new exit-code contract, updating tests and docs in one change.
4. Define the WIT interface: thin `run-git`, the error enum, the `unavailable`
   stub, and config according to the decision below.
5. Native host with `Command`. The range tests in `tests/cli.rs` stay green.
6. Build `wasm32-wasip3` and test it under Wasmtime. Work out size optimization
   without `wasm-opt` on the component.
7. Node host once jco runs the component with working output. Until then, keep
   the host minimal or wait.
8. Python packaging according to the decision below.
9. Exit-code mapping in each wrapper, with tests per `outcome` variant.
10. Benchmarks as in part 1. Native vs Wasmtime can run early, Node has to wait.

### Open questions

- Config: split into a provider, or keep Rust discovery over the WASI
  filesystem?
- Python: native binary in a wheel (gives up one `.wasm` for Python only), wait
  on wasmtime-py #333, or a second P2 build (two `.wasm` files, P2 untested)?
- `git-error` variants, and the matching `config-error`.
- Which exit code `unavailable` maps to. The handoff doesn't say.
- Packaging and publishing of the Node and Python wrappers, and how the wasm
  Node package relates to the current per-platform binary packages in `npm/`.
- Whether the Component Model makes preserving the context the host's job. This
  decides where the jco bug belongs.

### Out of scope

Unchanged from part 1.
