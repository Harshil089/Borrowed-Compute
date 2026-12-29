$ErrorActionPreference='Continue'
$t="C:\t"; New-Item -ItemType Directory $t -Force | Out-Null
function get($u,$f){ curl.exe -sSfL --retry 3 -o "$env:TEMP\$f" $u; if($LASTEXITCODE){echo "PROBE download failed $u"}; & C:\Windows\System32\tar.exe -xf "$env:TEMP\$f" -C $t; echo "PROBE unpack $f $LASTEXITCODE" }
get https://go.dev/dl/go1.27.5.windows-amd64.zip g.zip; $env:PATH="$t\go\bin;$env:PATH"; $env:GOROOT="$t\go"
icacls $t /grant "*S-1-15-2-1:(OI)(CI)(RX)" /T /Q | Out-Null
$env:PROBE_FILES="$PWD\.github\probe\go.json"
$env:PROBE_RUN=@'
echo hi>nul && echo nul fine
go version
go run .
go test ./...
'@
echo "##### as it is"
cargo test -p bc-agent --lib probe_language -- --ignored --nocapture
echo "##### with a NUL of its own"
$env:SIDLE_PROBE_NUL='1'
cargo test -p bc-agent --lib probe_language -- --ignored --nocapture
exit 0
