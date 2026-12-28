#!/bin/sh
# Build bc-desktop against a downloaded sysroot and smoke-run it headless:
# Xvfb display, an LD_PRELOAD shim redirecting WebKitGTK's build-time
# libexecdir into the sysroot, then assert the app window is mapped and the
# WebKit helper processes are alive.
#
# For hosts without the desktop sysroot installed system-wide and /usr
# read-only (no sudo): everything third-party — sysroot debs, the Xvfb
# closure, the shim — lives under the workdir.
#
# Usage:  scripts/desktop-run-check.sh [workdir]    (default: /tmp/desk-check)
# Needs:  cargo, gcc, curl, apt-get download + dpkg-deb (Debian/Ubuntu),
#         ~5 GB free in workdir. Run from anywhere; the repo root is
#         derived from this script's location.
#
# Recorded result (2026-12-25, this container): `cargo build -p bc-desktop`
# finished (only the pre-existing WindowEvent warning); window
# "Borrowed Compute" 1040x700 mapped on :99; WebKitWebProcess +
# WebKitNetworkProcess alive; window screenshot shows the rendered
# light-theme UI (2023 distinct colours). Re-verified end-to-end through
# this script on 2026-12-27; the first scripted pass there exposed the
# missing appindicator closure (step 1) — the app panics at startup when
# libayatana-appindicator3 is absent, and the panic lands in
# <config>/BorrowedCompute/logs/agent.log because the app captures stderr.
#
# Why the shim: libwebkit2gtk-4.1.so spawns its helpers from the
# build-time path /usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/ and honours no
# environment override. On this host /usr is read-only and the sysroot lives
# in the workdir, so execve-family calls are intercepted and the prefix
# rewritten. proot was the alternative but 5.1.0 leaves forked children in a
# ptrace stop, which kills the WebProcess.
set -eu
cd "$(dirname "$0")/.."
ROOT="$PWD"
W="${1:-/tmp/desk-check}"
DEBS="$W/debs"
SYS="$W/root"                       # extracted sysroot (build + run)
XV="$W/xvfb"                        # Xvfb + xwininfo/xwd closure
mkdir -p "$DEBS" "$SYS" "$XV"

# 1. Sysroot: the tauri-on-Linux dev closure — the set tauri's own docs list
#    (webkit, gtk, rsvg, appindicator, xdo, ssl): the tray icon dlopens
#    libayatana-appindicator3 at startup and panics without it. The security
#    mirror's index can list versions its pool no longer serves (404 on one
#    package fails the whole apt-get download call), so misses are retried
#    individually from the archive pool, resolved via the downloaded indices.
apt-get update -qq 2>/dev/null || true
curl -s http://archive.ubuntu.com/ubuntu/dists/noble-updates/main/binary-amd64/Packages.gz \
    -o "$W/Packages-main.gz" || true
curl -s http://archive.ubuntu.com/ubuntu/dists/noble-updates/universe/binary-amd64/Packages.gz \
    -o "$W/Packages-univ.gz" || true

dl() {
    # Skip packages a previous run already downloaded into this workdir.
    want=""
    for p in "$@"; do
        have=no
        for f in "$p"_*.deb; do [ -e "$f" ] && have=yes; done
        [ "$have" = yes ] && continue
        want="$want $p"
    done
    [ -n "$want" ] || return 0
    # shellcheck disable=SC2086
    apt-get download $want 2>/dev/null || true
    for p in $want; do
        miss=no
        for f in "$p"_*.deb; do [ -e "$f" ] && miss=yes; done
        [ "$miss" = yes ] && continue
        u="http://archive.ubuntu.com/ubuntu/$( \
            cat "$W/Packages-main.gz" "$W/Packages-univ.gz" 2>/dev/null | zcat | \
            awk -v P="$p" '$0=="" {a=0} $1=="Package:" && $2==P {a=1} a && /^Filename:/ {print $2; exit}' )"
        [ -n "$u" ] && { curl -sO "$u" || true; }
    done
}

LIST="$(apt-cache depends --recurse --no-recommends --no-suggests \
    --no-conflicts --no-breaks --no-replaces --no-enhances \
    libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev \
    libayatana-appindicator3-dev libxdo-dev libssl-dev 2>/dev/null \
    | grep -E "^[a-z0-9][a-z0-9.+-]*$" | sort -u)"
( cd "$DEBS" && dl $LIST )
( cd "$DEBS" && for d in *.deb; do dpkg -x "$d" "$SYS"; done )

# 2. Xvfb closure for the headless display and the window/screenshot checks.
XL="$(apt-cache depends --recurse --no-recommends --no-suggests \
    --no-conflicts --no-breaks --no-replaces --no-enhances \
    xvfb x11-utils x11-apps 2>/dev/null \
    | grep -E "^[a-z0-9][a-z0-9.+-]*$" | sort -u)"
( cd "$XV" && mkdir -p debs && cd debs && dl $XL )
( cd "$XV/debs" && for d in *.deb; do dpkg -x "$d" "$XV/root"; done )

# 3. Build against the sysroot.
env PKG_CONFIG_SYSROOT_DIR="$SYS" \
    PKG_CONFIG_PATH="$SYS/usr/lib/x86_64-linux-gnu/pkgconfig:$SYS/usr/share/pkgconfig" \
    LD_LIBRARY_PATH="$SYS/usr/lib/x86_64-linux-gnu" \
    cargo build -p bc-desktop

# 4. The exec shim: rewrite /usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/ to
#    $WEBKIT_LIBEXEC_DIR at exec time. glibc's execv/posix_spawn use hidden
#    internal entry points, so every PLT-reachable family member is covered.
cat > "$W/webkitpath.c" <<'EOF'
/* Redirect WebKitGTK's build-time libexecdir to $WEBKIT_LIBEXEC_DIR.
 * cc -shared -fPIC -o webkitpath.so webkitpath.c -ldl
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <spawn.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>

static const char A[] = "/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/";

/* Returns the redirected path in out, or NULL when nothing changes. */
static const char *redirect(const char *path, char *out, size_t outsz) {
	size_t la = sizeof(A) - 1;
	const char *b = getenv("WEBKIT_LIBEXEC_DIR");
	if (path != NULL && b != NULL && *b != '\0'
			&& strncmp(path, A, la) == 0) {
		snprintf(out, outsz, "%s%s", b, path + la);
		return out;
	}
	snprintf(out, outsz, "%s", path != NULL ? path : "");
	return NULL;
}

int execve(const char *path, char *const argv[], char *const envp[]) {
	char buf[512];
	const char *p = redirect(path, buf, sizeof(buf));
	return (int)syscall(SYS_execve, p != NULL ? p : path, argv, envp);
}

int execveat(int fd, const char *path, char *const argv[],
		char *const envp[], int flags) {
	char buf[512];
	const char *p = redirect(path, buf, sizeof(buf));
	return (int)syscall(SYS_execveat, fd, p != NULL ? p : path, argv, envp, flags);
}

int execv(const char *path, char *const argv[]) {
	char buf[512];
	const char *p = redirect(path, buf, sizeof(buf));
	if (p != NULL) return (int)syscall(SYS_execve, p, argv, environ);
	int (*next)(const char *, char *const []) = dlsym(RTLD_NEXT, "execv");
	return next(path, argv);
}

int execvp(const char *path, char *const argv[]) {
	char buf[512];
	const char *p = redirect(path, buf, sizeof(buf));
	if (p != NULL) return (int)syscall(SYS_execve, p, argv, environ);
	int (*next)(const char *, char *const []) = dlsym(RTLD_NEXT, "execvp");
	return next(path, argv);
}

int execvpe(const char *path, char *const argv[], char *const envp[]) {
	char buf[512];
	const char *p = redirect(path, buf, sizeof(buf));
	if (p != NULL) return (int)syscall(SYS_execve, p, argv, envp);
	int (*next)(const char *, char *const [], char *const [])
		= dlsym(RTLD_NEXT, "execvpe");
	return next(path, argv, envp);
}

int posix_spawn(pid_t *pid, const char *path,
		const posix_spawn_file_actions_t *fa, const posix_spawnattr_t *attr,
		char *const argv[], char *const envp[]) {
	char buf[512];
	const char *p = redirect(path, buf, sizeof(buf));
	int (*next)(pid_t *, const char *, const posix_spawn_file_actions_t *,
			const posix_spawnattr_t *, char *const [], char *const [])
		= dlsym(RTLD_NEXT, "posix_spawn");
	return next(pid, p != NULL ? p : path, fa, attr, argv, envp);
}

int posix_spawnp(pid_t *pid, const char *path,
		const posix_spawn_file_actions_t *fa, const posix_spawnattr_t *attr,
		char *const argv[], char *const envp[]) {
	char buf[512];
	const char *p = redirect(path, buf, sizeof(buf));
	int (*next)(pid_t *, const char *, const posix_spawn_file_actions_t *,
			const posix_spawnattr_t *, char *const [], char *const [])
		= dlsym(RTLD_NEXT, "posix_spawnp");
	return next(pid, p != NULL ? p : path, fa, attr, argv, envp);
}
EOF
cc -shared -fPIC -o "$W/webkitpath.so" "$W/webkitpath.c" -ldl

# 5. Headless run: Xvfb on a free display, then the app through the shim.
DN=99
for n in 99 98 97 96 95; do
    [ -e "/tmp/.X$n-lock" ] || { DN=$n; break; }
done
env LD_LIBRARY_PATH="$XV/root/usr/lib/x86_64-linux-gnu:$XV/root/lib/x86_64-linux-gnu" \
    "$XV/root/usr/bin/Xvfb" ":$DN" -screen 0 1280x800x24 &
XPID=$!
APID=""
trap 'kill $XPID $APID 2>/dev/null || true' EXIT
sleep 2

env DISPLAY=":$DN" GDK_BACKEND=x11 \
    LD_PRELOAD="$W/webkitpath.so" \
    WEBKIT_LIBEXEC_DIR="$SYS/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/" \
    LD_LIBRARY_PATH="$XV/root/usr/lib/x86_64-linux-gnu:$SYS/usr/lib/x86_64-linux-gnu" \
    WEBKIT_DISABLE_DMABUF_RENDERER=1 WEBKIT_DISABLE_COMPOSITING_MODE=1 \
    WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1 LIBGL_ALWAYS_SOFTWARE=1 \
    ./target/debug/bc-desktop &
APID=$!

# 6. Assert: the window is mapped and the WebKit helpers are alive. Poll — a
#    cold GTK/WebKit start under load can take well over 20 s.
i=0
while [ $i -lt 12 ]; do
    TREE="$(env DISPLAY=":$DN" LD_LIBRARY_PATH="$XV/root/usr/lib/x86_64-linux-gnu" \
        "$XV/root/usr/bin/xwininfo" -root -tree 2>/dev/null || true)"
    case "$TREE" in *"Borrowed Compute"*) break ;; esac
    sleep 5; i=$((i + 1))
done
case "$TREE" in
    *"Borrowed Compute"*) echo "== window mapped ==" ;;
    *) echo "== FAIL: no 'Borrowed Compute' window on :$DN =="
       # The app captures its stderr into agent.log (capture_stderr), so a
       # startup panic shows up there, not on the script's stdout.
       tail -4 "$HOME/.config/BorrowedCompute/logs/agent.log" 2>/dev/null || true
       kill $APID 2>/dev/null || true; exit 1 ;;
esac
i=0
while [ $i -lt 6 ]; do
    ps -eo comm | grep -q "WebKitWebProc" && break
    sleep 5; i=$((i + 1))
done
if ps -eo comm | grep -q "WebKitWebProc"; then
    echo "== WebKitWebProcess alive =="
else
    echo "== FAIL: WebKitWebProcess not running =="
    tail -4 "$HOME/.config/BorrowedCompute/logs/agent.log" 2>/dev/null || true
    kill $APID 2>/dev/null || true; exit 1
fi
env DISPLAY=":$DN" LD_LIBRARY_PATH="$XV/root/usr/lib/x86_64-linux-gnu" \
    "$XV/root/usr/bin/xwd" -root -out "$W/shot.xwd" 2>/dev/null || true
kill $APID 2>/dev/null || true
echo "== desktop check OK (screenshot: $W/shot.xwd) =="