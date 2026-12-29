$ErrorActionPreference='Continue'
$t="C:\t"; New-Item -ItemType Directory $t -Force | Out-Null
function get($u,$f){ curl.exe -sSfL --retry 3 -o "$env:TEMP\$f" $u; if($LASTEXITCODE){echo "PROBE download failed $u"}; & C:\Windows\System32\tar.exe -xf "$env:TEMP\$f" -C $t; echo "PROBE unpack $f $LASTEXITCODE" }
get https://builds.dotnet.microsoft.com/dotnet/Sdk/10.0.405/dotnet-sdk-10.0.405-win-x64.zip d.zip; $env:DOTNET_ROOT=$t; $env:DOTNET_ROLL_FORWARD='Major'; $env:PATH="$t;$env:PATH"
icacls $t /grant "*S-1-15-2-1:(OI)(CI)(RX)" /T /Q | Out-Null
$env:PROBE_FILES="$PWD\.github\probe\dotnet.json"
$env:PROBE_RUN=@'
echo hi>nul && echo nul fine
dotnet --version
dotnet build
dotnet run
'@
echo "##### as it is"
cargo test -p bc-agent --lib probe_language -- --ignored --nocapture
echo "##### with a NUL of its own"
$env:SIDLE_PROBE_NUL='1'
cargo test -p bc-agent --lib probe_language -- --ignored --nocapture
exit 0
