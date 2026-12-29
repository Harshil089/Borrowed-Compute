$ErrorActionPreference='Continue'
$t="C:\t"; New-Item -ItemType Directory $t -Force | Out-Null
function get($u,$f){ curl.exe -sSfL --retry 3 -o "$env:TEMP\$f" $u; if($LASTEXITCODE){echo "PROBE download failed $u"}; & C:\Windows\System32\tar.exe -xf "$env:TEMP\$f" -C $t; echo "PROBE unpack $f $LASTEXITCODE" }
get https://static.rust-lang.org/dist/rust-1.101.0-x86_64-pc-windows-gnu.tar.gz r.tgz; $r="$t\rust-1.101.0-x86_64-pc-windows-gnu"; New-Item -ItemType Directory $t\rust | Out-Null; foreach($c in 'rustc','cargo','rust-std-x86_64-pc-windows-gnu','rust-mingw'){ robocopy "$r\$c" $t\rust /E /MOVE /NFL /NDL /NJH /NJS /NP | Out-Null }; $env:PATH="$t\rust\bin;$env:PATH"
icacls $t /grant "*S-1-15-2-1:(OI)(CI)(RX)" /T /Q | Out-Null
$env:PROBE_FILES="$PWD\.github\probe\rust.json"
$env:PROBE_RUN=@'
echo hi>nul && echo nul fine
rustc -V
cargo run --release
cargo test
'@
echo "##### as it is"
cargo test -p bc-agent --lib probe_language -- --ignored --nocapture
echo "##### with a NUL of its own"
$env:SIDLE_PROBE_NUL='1'
cargo test -p bc-agent --lib probe_language -- --ignored --nocapture
exit 0
