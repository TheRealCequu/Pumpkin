#!/bin/sh
# Builds the probe plugin against the API jars that Paper unpacks into its folder "libraries".
set -eu

if [ $# -ne 2 ]; then
    echo "Usage: $0 LIBRARIES OUTPUT.jar" >&2
    exit 2
fi
source=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

mkdir "$work/stubs" "$work/jar"
classpath=$(find "$(cd "$1" && pwd)" -name '*.jar' | tr '\n' ':')
javac=${JAVA_HOME:+$JAVA_HOME/bin/}javac
"$javac" -proc:none -nowarn -cp "$classpath" -d "$work/stubs" $(find "$source/stubs" -name '*.java')
"$javac" -proc:none -Xlint:-classfile -cp "$classpath$work/stubs" -d "$work/jar" $(find "$source/src" -name '*.java')
cp "$source/plugin.yml" "$work/jar"
${JAVA_HOME:+$JAVA_HOME/bin/}jar cf "$2" -C "$work/jar" .
