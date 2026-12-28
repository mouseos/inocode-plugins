#!/usr/bin/env bash
# Builds the MCP servers taken from printing-press-library for every system.
# usage: build.sh <source> <out>
# <source> is a checkout of the commit in COMMIT; <out> gets the archives and SHA256SUMS.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
source=$(cd "$1" && pwd)
mkdir -p "$2"
out=$(cd "$2" && pwd)

[ "$(git -C "$source" rev-parse HEAD)" = "$(tr -d '\r\n' < "$here/COMMIT")" ]
git -C "$source" checkout -q -- library
git -C "$source" apply "$here/only-api-tools.patch"

export CGO_ENABLED=0 GOTOOLCHAIN=local GOFLAGS=-mod=readonly
for path in other/arxiv media-and-entertainment/hackernews other/open-meteo; do
    name=${path##*/}
    cd "$source/library/$path"
    go mod verify
    for system in windows/amd64 windows/arm64 darwin/amd64 darwin/arm64 linux/amd64 linux/arm64; do
        export GOOS=${system%/*} GOARCH=${system#*/}
        suffix=
        [ "$GOOS" = windows ] && suffix=.exe
        stage=$(mktemp -d)
        go build -trimpath -buildvcs=false -ldflags "-s -w" -o "$stage/$name-pp-mcp$suffix" "./cmd/$name-pp-mcp"
        cp LICENSE NOTICE "$stage/"
        cp "$here/only-api-tools.patch" "$stage/CHANGES.patch"
        # The licences of the modules built into the program.
        go list -deps -f '{{with .Module}}{{if not .Main}}{{.Path}} {{.Dir}}{{end}}{{end}}' "./cmd/$name-pp-mcp" | sort -u |
            while read -r module folder; do
                mkdir -p "$stage/licenses/$module"
                find "$folder" -maxdepth 1 -type f \( -iname 'LICENSE*' -o -iname 'COPYING*' -o -iname 'NOTICE*' \) \
                    -exec cp {} "$stage/licenses/$module/" \;
                [ -n "$(ls -A "$stage/licenses/$module")" ] || { echo "no licence for $module" >&2; exit 1; }
            done
        cp "$(go env GOROOT)/LICENSE" "$stage/licenses/go-LICENSE"
        chmod -R u+rwX "$stage"
        tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -C "$stage" -cf - . |
            gzip -n > "$out/$name-$GOOS-$GOARCH.tar.gz"
        rm -rf "$stage"
    done
done
cd "$out"
sha256sum ./*.tar.gz | sed 's|\./||' > SHA256SUMS
