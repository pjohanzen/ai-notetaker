# Puts the workspace-local Rust toolchain on PATH. Use:  source scripts/env.sh
# Works from the main checkout and from any git worktree of it.
_common="$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" || {
  echo "env.sh: run this from inside the repository" >&2; return 1; }
_main="$(dirname "$_common")"
if [ -x "$_main/.toolchain.nosync/cargo/bin/cargo" ]; then
  export RUSTUP_HOME="$_main/.toolchain.nosync/rustup"
  export CARGO_HOME="$_main/.toolchain.nosync/cargo"
  # cmake builds whisper.cpp.
  export PATH="$CARGO_HOME/bin:$_main/.toolchain.nosync/cmake/CMake.app/Contents/bin:$PATH"
fi
unset _common _main
