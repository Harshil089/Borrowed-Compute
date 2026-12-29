$ErrorActionPreference='Continue'
$t="C:\t"; New-Item -ItemType Directory $t -Force | Out-Null
function get($u,$f){ curl.exe -sSfL --retry 3 -o "$env:TEMP\$f" $u; if($LASTEXITCODE){echo "PROBE download failed $u"}; & C:\Windows\System32\tar.exe -xf "$env:TEMP\$f" -C $t; echo "PROBE unpack $f $LASTEXITCODE" }
get https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13.1%2B2/OpenJDK21U-jdk_x64_windows_hotspot_21.0.13.1_2.zip j.zip; get https://dlcdn.apache.org/maven/maven-3/3.10.3/binaries/apache-maven-3.10.3-bin.zip m.zip; get https://services.gradle.org/distributions/gradle-9.9.4-bin.zip gr.zip; $env:JAVA_HOME=(Get-ChildItem $t -Directory jdk*).FullName; $env:PATH="$env:JAVA_HOME\bin;$t\apache-maven-3.10.3\bin;$t\gradle-9.9.4\bin;$env:PATH"
icacls $t /grant "*S-1-15-2-1:(OI)(CI)(RX)" /T /Q | Out-Null
$env:PROBE_FILES="$PWD\.github\probe\java.json"
$env:PROBE_RUN=@'
echo hi>nul && echo nul fine
java -version
mvn -B -q package && echo maven fine
gradle build --console=plain
'@
echo "##### as it is"
cargo test -p bc-agent --lib probe_language -- --ignored --nocapture
echo "##### with a NUL of its own"
$env:SIDLE_PROBE_NUL='1'
cargo test -p bc-agent --lib probe_language -- --ignored --nocapture
exit 0
