#!/bin/sh
# Packs a Linux x86_64 build of the server into a jar that starts it.
set -eu

if [ $# -ne 2 ]; then
    echo "Usage: $0 BINARY OUTPUT.jar" >&2
    exit 2
fi
source=$(cd "$(dirname "$0")" && pwd)/Starter.java
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

mkdir "$work/jar"
strip -o "$work/jar/phynix" "$1"
if ! readelf -h "$work/jar/phynix" | grep -q 'X86-64'; then
    echo "$1 is not an x86_64 executable" >&2
    exit 1
fi
cat > "$work/jar/build.properties" <<EOF
sha256=$(sha256sum < "$work/jar/phynix" | cut -d ' ' -f 1)
size=$(wc -c < "$work/jar/phynix")
glibc=$(objdump -T "$work/jar/phynix" | grep -o 'GLIBC_2\.[0-9]*' | sort -Vu | tail -n 1 | cut -c 7-)
EOF

# Java 8 is the oldest version that panels offer.
javac --release 8 -Xlint:-options -d "$work/jar" "$source"
printf 'Main-Class: Starter\n' > "$work/manifest"
jar cfm "$2" "$work/manifest" -C "$work/jar" .
ls -lh "$2"
