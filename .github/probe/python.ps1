$ErrorActionPreference='Continue'
$t="C:\t"; New-Item -ItemType Directory $t -Force | Out-Null
function get($u,$f){ curl.exe -sSfL --retry 3 -o "$env:TEMP\$f" $u; if($LASTEXITCODE){echo "PROBE download failed $u"}; & C:\Windows\System32\tar.exe -xf "$env:TEMP\$f" -C $t; echo "PROBE unpack $f $LASTEXITCODE" }
get https://www.nuget.org/api/v2/package/python/3.13.17 p.zip; $env:PROBE_PATH="$t\tools"
icacls $t /grant "*S-1-15-2-1:(OI)(CI)(RX)" /T /Q | Out-Null
$env:PROBE_FILES="$PWD\.github\probe\python.json"
$env:PROBE_RUN=@'
echo hi>nul && echo nul fine
cmd /c "echo hi>nul" && echo child nul fine
python -m venv --without-pip .venv && .venv\Scripts\python -c "print(1)"
python -m venv .venv && .venv\Scripts\pip install -q requests pytest && .venv\Scripts\python app.py && .venv\Scripts\python -m pytest --version
python mp.py
python aio.py
git init -q . && git status --short
'@
echo "##### mode 1"
$env:SIDLE_PROBE_NUL="1"
cargo test -p bc-agent --lib probe_language -- --ignored --nocapture
echo "##### mode 2"
$env:SIDLE_PROBE_NUL="2"
cargo test -p bc-agent --lib probe_language -- --ignored --nocapture
exit 0
