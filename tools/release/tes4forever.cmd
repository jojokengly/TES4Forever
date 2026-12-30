@echo off
rem Runs TES4Forever (auto-discovers schemas\oblivion and schemas\nif beside tes4forever.exe).
rem With no arguments it opens on the main menu. Game data: asked for at the first start and
rem kept in Documents\My Games\TES4Forever\TES4Forever.ini; --data "..." or TES4FOREVER_DATA
rem overrides it.
rem Examples: tes4forever.cmd                                (the main menu)
rem           tes4forever.cmd --play --cell ImperialDungeon01 (playing, in ImperialDungeon01)
rem           tes4forever.cmd --explore                      (the free-camera explorer)
set "HERE=%~dp0"
"%HERE%tes4forever.exe" %*
