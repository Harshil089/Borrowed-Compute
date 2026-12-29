$ErrorActionPreference='Continue'
$t="C:\t"; New-Item -ItemType Directory $t -Force | Out-Null
function get($u,$f){ curl.exe -sSfL --retry 3 -o "$env:TEMP\$f" $u; if($LASTEXITCODE){echo "PROBE download failed $u"}; & C:\Windows\System32\tar.exe -xf "$env:TEMP\$f" -C $t; echo "PROBE unpack $f $LASTEXITCODE" }
get https://github.com/Kitware/CMake/releases/download/v4.5.2/cmake-4.5.2-windows-x86_64.zip c.zip; get https://github.com/mstorsjo/llvm-mingw/releases/download/20261215/llvm-mingw-20261215-ucrt-x86_64.zip l.zip; get https://github.com/ninja-build/ninja/releases/download/v1.13.2/ninja-win.zip n.zip; $env:CMAKE_GENERATOR='Ninja'; $env:PATH="$t;$t\cmake-4.5.2-windows-x86_64\bin;$t\llvm-mingw-20261215-ucrt-x86_64\bin;$env:PATH"
icacls $t /grant "*S-1-15-2-1:(OI)(CI)(RX)" /T /Q | Out-Null
$env:PROBE_FILES="$PWD\.github\probe\cpp.json"
$env:PROBE_RUN=@'
echo hi>nul && echo nul fine
cmake --version
cmake -S . -B build && cmake --build build --parallel && ctest --test-dir build && build\x.exe
'@
echo "##### as it is"
cargo test -p bc-agent --lib probe_language -- --ignored --nocapture
echo "##### with a NUL of its own"
$env:SIDLE_PROBE_NUL='1'
cargo test -p bc-agent --lib probe_language -- --ignored --nocapture
exit 0
