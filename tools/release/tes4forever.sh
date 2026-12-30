#!/bin/sh
# Runs TES4Forever (auto-discovers schemas/oblivion and schemas/nif beside tes4forever).
# With no arguments it opens on the main menu. Game data: pass --data with your Oblivion
# Data folder (read-only) or set Path= under [Game] in the home's TES4Forever.ini.
# Examples: ./tes4forever.sh --data ~/Oblivion/Data            (the main menu)
#           ./tes4forever.sh --play --cell ImperialDungeon01   (playing, in ImperialDungeon01)
#           ./tes4forever.sh --explore                         (the free-camera explorer)
here=$(cd "$(dirname "$0")" && pwd)
exec "$here/tes4forever" "$@"
