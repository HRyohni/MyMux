# Source before cargo in Git Bash: puts rustup's cargo and the WinLibs MinGW tools (dlltool, gcc) on PATH.
export PATH="$HOME/.cargo/bin:$(ls -d /c/Users/Kulen/AppData/Local/Microsoft/WinGet/Packages/BrechtSanders.WinLibs*/mingw64/bin 2>/dev/null | head -1):$PATH"
