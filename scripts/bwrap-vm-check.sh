#!/bin/sh
# Exercise the wrapped (bubblewrap) branch of the harbor-tools sandbox against a
# real bwrap and real kernel namespace creation, on hosts whose container blocks
# CLONE_NEWUSER regardless of the binary (seccomp profile, zero capabilities).
#
# Method: boot a QEMU micro-VM (TCG, no KVM needed) with the repo's own kernel
# deb, and run the harbor_tools test binary inside it as an unprivileged user.
# The VM's kernel creates real user/mount/pid namespaces, so the probe finds a
# real bwrap and the wrapped branch runs without the tests/bin/bwrap fixture.
#
# Usage:  scripts/bwrap-vm-check.sh [workdir]     (default: /tmp/bwrap-vm)
# Needs:  cargo, curl, apt-get download + dpkg-deb (Debian/Ubuntu userland),
#         ~2 GB free in workdir. No sudo. Run from anywhere; the repo root is
#         derived from this script's location.
#
# Recorded result (2026-12-25, this container): 12/12 harbor_tools tests pass in
# the VM under kernel 7.0.0-56-generic with uid 1000 — `TEST-EXIT=0`, no fixture
# re-exec (`bwrap_available()` true, real branch). On the host itself the same
# suite re-execs the fixture instead; see docs/harbor_tools/sandbox.md.
set -eu
cd "$(dirname "$0")/.."
ROOT="$PWD"
W="${1:-/tmp/bwrap-vm}"
DEBS="$W/debs"
RD="$W/root"          # extracted debs (qemu, busybox, bwrap, kernel)
IR="$W/initrd"        # initramfs tree
mkdir -p "$DEBS" "$RD" "$IR"

# 1. The test binary: built, never assumed.
cargo test -p bc-harbor --features harbor-tools --no-run
BIN="$(ls -t target/debug/deps/harbor_tools-* | grep -v '\.d$' | head -1)"

# 2. Packages. The security mirror's index can list versions its pool no
#    longer serves (404 on one package fails the whole apt-get download
#    call), so misses are retried individually from the archive pool,
#    resolved via downloaded package indices.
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
    qemu-system-x86 qemu-utils busybox-static bubblewrap libcap2 libselinux1 \
    libpcre2-8-0 2>/dev/null | grep -E "^[a-z0-9][a-z0-9.+-]*$" | sort -u)"
( cd "$DEBS" && dl $LIST )
# Kernel: the newest generic image listed in the dists index (pinned here to
# what this script last verified; adjust after a distro bump).
KPKG=linux-image-7.0.0-56-generic
KVER=7.0.0-56.56~24.04.1
if [ ! -e "$DEBS/${KPKG}_${KVER}_amd64.deb" ]; then
    ( cd "$DEBS" && curl -sO "http://archive.ubuntu.com/ubuntu/pool/main/l/linux-signed-hwe-7.0/${KPKG}_${KVER}_amd64.deb" )
fi
( cd "$DEBS" && for d in *.deb; do dpkg -x "$d" "$RD"; done )

# 3. Initramfs: busybox, the real bwrap with its libraries at the default
#    loader paths (the run's scrubbed environment carries no LD_LIBRARY_PATH),
#    the test binary, and the fixture/docs at the absolute paths the binary
#    embeds (CARGO_MANIFEST_DIR of the host that built it).
for d in bin etc lib64 vmroot tmp proc sys dev usr/bin lib/x86_64-linux-gnu; do mkdir -p "$IR/$d"; done
cp "$RD"/usr/bin/busybox "$IR/bin/busybox"
# The kernel runs /init through its #!/bin/sh shebang before the init script
# can install applets, so the links init itself needs must pre-exist (relative
# targets, resolved inside the initramfs).
ln -sf busybox "$IR/bin/sh"
ln -sf busybox "$IR/bin/mount"
cp "$RD"/usr/bin/bwrap "$IR/usr/bin/bwrap"
for l in libcap.so.2 libselinux.so.1 libpcre2-8.so.0; do
    cp "$RD"/usr/lib/x86_64-linux-gnu/$l "$IR/lib/x86_64-linux-gnu/" 2>/dev/null \
      || cp "$RD"/lib/x86_64-linux-gnu/$l "$IR/lib/x86_64-linux-gnu/"
done
# The test binary's shared libraries go at the default loader path: the
# wrapped branch runs the suite with a scrubbed environment (no
# LD_LIBRARY_PATH), so a vmroot-only copy would not be found.
for l in $(ldd "$BIN" | awk '/=> \//{print $3}'); do
    cp "$l" "$IR/lib/x86_64-linux-gnu/" \
      || cp "/lib/x86_64-linux-gnu/$(basename "$l")" "$IR/lib/x86_64-linux-gnu/"
done
cp /lib64/ld-linux-x86-64.so.2 "$IR/lib64/"
cp "$BIN" "$IR/vmroot/harbor_tools"
REL="${ROOT#*/}"                       # drop the leading /
mkdir -p "$IR/$REL/crates/bc-harbor/tests/bin" "$IR/$REL/docs/harbor_tools"
cp "$ROOT/crates/bc-harbor/tests/bin/bwrap" "$IR/$REL/crates/bc-harbor/tests/bin/"
cp "$ROOT"/docs/harbor_tools/*.md "$IR/$REL/docs/harbor_tools/"
printf 'runner:x:1000:1000::/tmp:/bin/sh\n' > "$IR/etc/passwd"
printf 'runner:x:1000:\n' > "$IR/etc/group"
cat > "$IR/init" <<EOF
#!/bin/sh
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev
mount -t tmpfs tmp /tmp
busybox --install -s /bin
chmod 1777 /tmp
export PATH=/usr/bin:/bin
echo "VM-UP kernel=\$(uname -r)"
su runner -c 'unshare -Ur echo USERNS-OK-\$(id -u)'
su runner -c 'bwrap --ro-bind / / --dev /dev --proc /proc /bin/echo HELLO-FROM-REAL-BWRAP'
cd $ROOT/crates/bc-harbor
su runner -c '/vmroot/harbor_tools --test-threads=2; echo TEST-EXIT=\$?'
sync
poweroff -f
EOF
chmod +x "$IR/init"
( cd "$IR" && find . | "$RD"/usr/bin/busybox cpio -o -H newc 2>/dev/null \
    | gzip > "$W/init.cpio.gz" )

# 4. Boot. QEMU_MODULE_DIR because the debs extracted outside /usr; seabios and
#    the option-rom data directory likewise.
QEMU="$RD/usr/bin/qemu-system-x86_64"
echo "== booting $QEMU (TCG; a couple of minutes) =="
env QEMU_MODULE_DIR="$RD/usr/lib/x86_64-linux-gnu/qemu" \
    LD_LIBRARY_PATH="$RD/usr/lib/x86_64-linux-gnu:$RD/lib/x86_64-linux-gnu" \
    timeout 900 "$QEMU" \
    -kernel "$RD"/boot/vmlinuz-*-generic \
    -initrd "$W/init.cpio.gz" \
    -append "console=ttyS0 panic=-1" \
    -accel tcg,thread=multi -smp 4 \
    -nographic -no-reboot -m 2G \
    -nic none -vga none \
    -bios "$RD"/usr/share/seabios/bios-256k.bin \
    -L "$RD/usr/share/qemu" | tee "$W/console.log"
grep -q "TEST-EXIT=0" "$W/console.log" && echo "== VM check OK ==" || {
    echo "== VM check FAILED (see $W/console.log) =="; exit 1; }