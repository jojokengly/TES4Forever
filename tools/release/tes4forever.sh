#!/bin/sh
# Runs NVForever with the schemas shipped beside it (nvforever also finds them itself when
# started directly). With no arguments it opens on the main menu. Game data: pass --data
# with your Fallout New Vegas folder (read-only) or set Path= under [Game] in the home's
# TES4Forever.ini.
# Examples: ./tes4forever.sh --data ~/FalloutNV           (the main menu)
#           ./tes4forever.sh --play --cell Primm         (playing, straight in Primm)
#           ./tes4forever.sh --explore                   (the free-camera explorer)
here=$(cd "$(dirname "$0")" && pwd)
exec "$here/tes4forever" --esm-schema "$here/schemas/fnv" --nif-schema "$here/schemas/nif" "$@"
