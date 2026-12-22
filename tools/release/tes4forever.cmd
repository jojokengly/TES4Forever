@echo off
rem Runs NVForever with the schemas shipped beside it (tes4forever.exe also finds them itself
rem when double-clicked). With no arguments it opens on the main menu. Game data: asked for at
rem the first start and kept in Documents\My Games\TES4Forever\TES4Forever.ini; --data "..." or
rem TES4FOREVER_DATA overrides it.
rem Examples: tes4forever.cmd                         (the main menu)
rem           tes4forever.cmd --play --cell Primm     (playing, straight in Primm)
rem           tes4forever.cmd --explore               (the free-camera explorer)
set "HERE=%~dp0"
"%HERE%tes4forever.exe" --esm-schema "%HERE%schemas\fnv" --nif-schema "%HERE%schemas\nif" %*
